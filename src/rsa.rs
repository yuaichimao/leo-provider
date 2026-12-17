//! 小猿登录用的 RSA/ECB/PKCS1Padding 加密（纯 Rust，大整数运算）。

use crate::rsa_key;
use base64::Engine;

/// 一个 1024 位无符号整数，用 16 个 u64 limb 小端表示。
type Big = [u64; 16];

fn from_be_bytes(bytes: &[u8]) -> Big {
    let mut out = [0u64; 16];
    for (i, b) in bytes.iter().enumerate() {
        let rev = bytes.len() - 1 - i;
        out[rev / 8] |= (*b as u64) << (8 * (rev % 8));
    }
    out
}

fn to_be_bytes(n: &Big) -> [u8; 128] {
    let mut out = [0u8; 128];
    for (i, limb) in n.iter().enumerate() {
        for j in 0..8 {
            let byte = (limb >> (8 * j)) & 0xff;
            out[127 - (i * 8 + j)] = byte as u8;
        }
    }
    out
}

fn bit_len(n: &Big) -> usize {
    for i in (0..16).rev() {
        if n[i] != 0 {
            return i * 64 + (64 - n[i].leading_zeros() as usize);
        }
    }
    0
}

fn cmp(a: &Big, b: &Big) -> std::cmp::Ordering {
    for i in (0..16).rev() {
        if a[i] != b[i] {
            return a[i].cmp(&b[i]);
        }
    }
    std::cmp::Ordering::Equal
}

fn sub_assign(a: &mut Big, b: &Big) {
    let mut borrow = 0u64;
    for i in 0..16 {
        let (r1, b1) = a[i].overflowing_sub(b[i]);
        let (r2, b2) = r1.overflowing_sub(borrow);
        a[i] = r2;
        borrow = (b1 as u64) + (b2 as u64);
    }
}

/// 返回 2^1024 - m（m != 0）。
fn two_pow_complement(m: &Big) -> Big {
    let mut out = [0u64; 16];
    for i in 0..16 {
        out[i] = !m[i];
    }
    let mut carry = 1u64;
    for limb in out.iter_mut() {
        let (s, c) = limb.overflowing_add(carry);
        *limb = s;
        carry = c as u64;
        if carry == 0 {
            break;
        }
    }
    out
}

/// a = (a + b) mod m，要求 a < m、b < m；溢出 2^1024 时用 neg_m 折回。
fn add_mod(a: &mut Big, b: &Big, m: &Big, neg_m: &Big) {
    // 检测 a + b >= 2^1024：等价于 a > (2^1024 - 1) - b
    let mut max_minus_b = [0u64; 16];
    let mut borrow = 0u64;
    for i in 0..16 {
        let (r1, b1) = u64::MAX.overflowing_sub(b[i]);
        let (r2, b2) = r1.overflowing_sub(borrow);
        max_minus_b[i] = r2;
        borrow = (b1 as u64) + (b2 as u64);
    }
    let overflow = cmp(a, &max_minus_b) == std::cmp::Ordering::Greater;

    let mut carry = 0u128;
    for i in 0..16 {
        let s = a[i] as u128 + b[i] as u128 + carry;
        a[i] = s as u64;
        carry = s >> 64;
    }
    if overflow {
        // 真实和 S > 2^1024；当前 a = S - 2^1024，加 (2^1024 - m) 得 S - m（< m）
        let mut c = 0u128;
        for i in 0..16 {
            let s = a[i] as u128 + neg_m[i] as u128 + c;
            a[i] = s as u64;
            c = s >> 64;
        }
    } else if cmp(a, m) != std::cmp::Ordering::Less {
        sub_assign(a, m);
    }
}

/// r = 2r mod m（要求 r < m）。
fn double_mod(r: &mut Big, m: &Big, neg_m: &Big) {
    let overflow = (r[15] >> 63) & 1 == 1;
    let mut carry = 0u64;
    for limb in r.iter_mut() {
        let next = *limb >> 63;
        *limb = (*limb << 1) | carry;
        carry = next;
    }
    if overflow {
        let mut c = 0u128;
        for i in 0..16 {
            let s = r[i] as u128 + neg_m[i] as u128 + c;
            r[i] = s as u64;
            c = s >> 64;
        }
    } else if cmp(r, m) != std::cmp::Ordering::Less {
        sub_assign(r, m);
    }
}

/// reduce a mod m（二进制长除法，r 始终 < m）。
fn reduce(a: &Big, m: &Big, neg_m: &Big) -> Big {
    if m.iter().all(|&x| x == 0) {
        return *a;
    }
    let mut r = [0u64; 16];
    let bits = bit_len(a);
    for i in (0..bits).rev() {
        double_mod(&mut r, m, neg_m);
        if (a[i / 64] >> (i % 64)) & 1 == 1 {
            let mut one = [0u64; 16];
            one[0] = 1;
            add_mod(&mut r, &one, m, neg_m);
        }
    }
    r
}

/// 模乘：r = a * b mod m（二进制 double-and-add，全程无溢出截断）。
fn mul_mod(a: &Big, b: &Big, m: &Big) -> Big {
    let neg_m = two_pow_complement(m);
    let mut result = [0u64; 16];
    let mut cur = reduce(a, m, &neg_m);
    let bits = bit_len(b);
    for i in 0..bits {
        if ((b[i / 64] >> (i % 64)) & 1) == 1 {
            add_mod(&mut result, &cur, m, &neg_m);
        }
        double_mod(&mut cur, m, &neg_m);
    }
    result
}

/// 模幂：r = base^exp mod m。
fn pow_mod(base: &Big, exp: &Big, m: &Big) -> Big {
    let neg_m = two_pow_complement(m);
    let mut result = [0u64; 16];
    result[0] = 1;
    let mut b = reduce(base, m, &neg_m);
    let bits = bit_len(exp);
    for i in 0..bits {
        if ((exp[i / 64] >> (i % 64)) & 1) == 1 {
            result = mul_mod(&result, &b, m);
        }
        b = mul_mod(&b, &b, m);
    }
    result
}

/// RSA/ECB/PKCS1Padding 加密 → Base64。
///
/// 对应 Java: `Cipher.getInstance("RSA/ECB/PKCS1Padding")`，
/// 明文长度上限 = 密钥字节数(128) - 11。
pub fn encrypt(plain: &str) -> Result<String, String> {
    let msg = plain.as_bytes();
    if msg.is_empty() {
        return Err("待加密内容为空".into());
    }
    if msg.len() > 128 - 11 {
        return Err(format!("待加密内容过长（{} 字节，上限 117）", msg.len()));
    }
    // EM = 0x00 || 0x02 || PS(随机非零字节) || 0x00 || M
    let mut em = [0u8; 128];
    em[1] = 0x02;
    let ps_len = 128 - 3 - msg.len();
    let seed = crate::util::random_bytes(ps_len.max(1));
    for i in 0..ps_len {
        let mut b = seed[i % seed.len()];
        if b == 0 {
            b = 0x01;
        }
        em[2 + i] = b;
    }
    em[2 + ps_len] = 0x00;
    em[2 + ps_len + 1..].copy_from_slice(msg);

    let m = from_be_bytes(&rsa_key::MODULUS);
    let x = from_be_bytes(&em);
    let exp = {
        let mut e = [0u64; 16];
        e[0] = rsa_key::EXPONENT as u64;
        e
    };
    let y = pow_mod(&x, &exp, &m);
    let out = to_be_bytes(&y);
    Ok(base64::engine::general_purpose::STANDARD.encode(out))
}
