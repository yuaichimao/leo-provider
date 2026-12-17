//! 内置设备链池（ks_persistent / ks_deviceid / ks_sess）。
//! 数据来自桌面工具 vendor/pk/builtin-chains.js，转成 JSON 内嵌。

/// 61 条设备链的 JSON 文本，结构：[{label, deviceId, cookies:[{name,value,domain,path}]}]
pub const CHAINS_JSON: &str = include_str!("builtin_chains.json");
