//! tick-api 全接口示例。只有 get_strategy_name 必填，实际策略只需重写用到的方法。
//! 想观察全部行情回调，请打开 order、trade、quote 和 orderbook。交易回报在实际报单后触发。
//! 同股串行、异股并发。时间是 HHMMSSmmm，价格和资金为万分之一元，数量为股。
use tick_api::prelude::PluginApi;
pub mod strategy;

/// 唯一需要手写的 C 入口，公共库绑定策略实例和 API 版本。
#[unsafe(no_mangle)]
pub extern "C" fn strategy_plugin() -> PluginApi {
    PluginApi::new(&strategy::策略)
}
