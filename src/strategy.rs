//! 策略只实现需要的回调。跨库传输由 abi 模块处理，Rust trait 对象不跨过动态库边界。
use crate::{R, abi::Context, market::*, rows::*, trade::*};

/// 同一个策略可同时处理多只股票，同一证券的所有回调在同一线程内串行执行。
/// 只需定义唯一名称。初始资金默认五十万元，回调默认成功返回。回调中不要保存行情或上下文的地址。
///
/// 漏写策略名称时应在编译期报错。
/// ```compile_fail,E0046
/// use tick_api::prelude::Strategy;
/// struct Unnamed;
/// impl Strategy for Unnamed {}
/// ```
pub trait Strategy: Sync + 'static {
    /// 唯一必填方法。返回本实例的唯一名称，热更新必须保持名称一致。
    fn get_strategy_name(&self) -> &'static str;

    /// 模拟账户初始资金，单位为整数元。首次开户时生效，热更新沿用已有账户。
    fn initial_cash(&self) -> i64 {
        500_000
    }

    /// 首次加载以及每次加载候选库时准备资源。
    fn on_load(&self, _ctx: &Context<'_>) -> R {
        Ok(())
    }

    /// 读取旧库传入的状态。首次挂载没有数据，返回错误会拒绝本次更新。
    fn on_mount(&self, _ctx: &Context<'_>) -> R {
        Ok(())
    }

    /// 初次挂载成功后执行一次初始化，热更新不重复执行。
    fn on_init(&self, _ctx: &Context<'_>) -> R {
        Ok(())
    }

    /// 交易日开始，当前日期见 ctx.event.date。
    fn on_day_start(&self, _ctx: &Context<'_>) -> R {
        Ok(())
    }

    /// 本证券首条行情前初始化个股状态，其他股票可能同时进入。
    fn on_symbol_start(&self, _ctx: &Context<'_>) -> R {
        Ok(())
    }

    /// 个股结算和撤余结束，可汇总当前证券对应的策略统计。
    fn on_symbol_end(&self, _ctx: &Context<'_>) -> R {
        Ok(())
    }

    /// 当天所有证券都处理完毕，可以汇总当日数据。
    fn on_day_end(&self, _ctx: &Context<'_>) -> R {
        Ok(())
    }

    /// 更新前用 ctx.save_state 保存数据，旧实例应保留回退所需状态。
    fn on_reload_before(&self, _ctx: &Context<'_>) -> R {
        Ok(())
    }

    /// 新实例挂载成功后恢复工作，失败则沿用旧库。
    fn on_reload_after(&self, _ctx: &Context<'_>) -> R {
        Ok(())
    }

    /// 卸载前停止策略启动的任务并等待其退出。
    fn on_unload(&self, _ctx: &Context<'_>) -> R {
        Ok(())
    }

    /// 市场新增委托。按需用 order.orderbook() 查看更新后的盘口。
    fn on_order(&self, _ctx: &Context<'_>, _order: &Order<'_>) -> R {
        Ok(())
    }

    /// 市场逐笔成交。按需用 trade.orderbook() 查看当前盘口。
    fn on_trade(&self, _ctx: &Context<'_>, _trade: &Trade<'_>) -> R {
        Ok(())
    }

    /// 单独订阅 cancel 即可接收沪市 D 和深市 C。启用盘口时可查到撤单后的余量。
    fn on_cancel(&self, _ctx: &Context<'_>, _cancel: &Cancel<'_>) -> R {
        Ok(())
    }

    /// 行情快照直接借用原行，不替代逐笔合成的盘口。
    fn on_quote(&self, _ctx: &Context<'_>, _quote: &QuoteRow<'_>) -> R {
        Ok(())
    }

    /// 独立推送本股合成盘口，关闭委托、成交和快照推送仍然有效。
    /// 同条逐笔先回调原行，再以相同的事件号借出更新后的十档。盘口回调的 ctx.raw 为空。
    fn on_orderbook(&self, _ctx: &Context<'_>, _book: &OrderBookView) -> R {
        Ok(())
    }

    /// 本策略的委托状态变更，含累计成交量。
    fn on_order_update(&self, _ctx: &Context<'_>, _order: &OrderUpdate) -> R {
        Ok(())
    }

    /// 本策略单次成交，和市场逐笔成交分开处理。
    fn on_execution(&self, _ctx: &Context<'_>, _execution: &Execution) -> R {
        Ok(())
    }

    /// 本策略成功撤销的剩余数量。
    fn on_cancel_update(&self, _ctx: &Context<'_>, _cancel: &CancelUpdate) -> R {
        Ok(())
    }

    /// 当前证券的总持仓与可卖股数。
    fn on_position(&self, _ctx: &Context<'_>, _position: &Position) -> R {
        Ok(())
    }

    /// 本策略的资金变化，单位为万分之一元。
    fn on_account(&self, _ctx: &Context<'_>, _account: &Account) -> R {
        Ok(())
    }

    /// 交易通道拒绝请求时附带宿主订单号与错误码。
    fn on_trade_error(&self, _ctx: &Context<'_>, _error: &TradeError) -> R {
        Ok(())
    }
}
