//! 修改交易规则时，只需改这里的独立函数，重新编译后热替换同名 DLL。
//! 函数只借用本次回调传入的实例，不保存旧 DLL 的实例地址、函数指针或行情引用。
use super::{仓位, 在途单号, 已尝试, 盘口演示};
use std::sync::atomic::Ordering::Relaxed;
use tick_api::prelude::*;

/// 可在热更新时修改报单时段。调试时检查当前实例已恢复交易日。
fn 可报单(实例: &盘口演示, ctx: &Context<'_>) -> bool {
    debug_assert_eq!(实例.交易日.load(Relaxed), ctx.event.date);
    !已尝试.get() && (93_000_000..113_000_000).contains(&ctx.event.time)
}

/// 热更新可修改资金检查规则，余额仍从宿主管理的同一策略账户读取。
fn 资金足够(实例: &盘口演示, ctx: &Context<'_>, 价格: i64) -> R<bool> {
    let 资金 = ctx.get_account().ok_or("未取得资金")?;
    Ok(资金.available >= 价格.saturating_mul(实例.买入股数))
}

/// 委托触发的决策。热更新可调整申报量过滤条件，继续使用已挂载的实例数据。
pub(super) fn 按委托报单(实例: &盘口演示, ctx: &Context<'_>, order: &Order<'_>) -> R {
    if !可报单(实例, ctx) || *order.order_qty <= 0 {
        return Ok(());
    }
    let Some(ob) = order.orderbook() else {
        return Ok(());
    };
    按买卖一交易(实例, ctx, ob)
}

/// 热更新可调整盘口信号，继续使用已挂载的实例数据。委托回调已尝试过时跳过重复报单。
pub(super) fn 按盘口报单(实例: &盘口演示, ctx: &Context<'_>, ob: &OrderBookView) -> R {
    if !可报单(实例, ctx) || ob.phase != Phase::Morning {
        return Ok(());
    }
    按买卖一交易(实例, ctx, ob)
}

/// 热更新示例：可单独修改此函数的买卖条件，沿用已经挂载的策略数据。
/// 保持策略名、API 版本和挂载格式兼容。旧库在 on_reload_before 保存累计计数，
/// 新库在 on_mount 恢复，资金和持仓仍由宿主保管。这里接收新库的实例引用。
fn 按买卖一交易(实例: &盘口演示, ctx: &Context<'_>, ob: &OrderBookView) -> R {
    // 按买一卖出隔夜持仓，空仓时按卖一买入。没有对手价时继续等待行情。
    let 持仓 = 仓位.get();
    let 结果 = if 持仓.available > 0 && ob.bids[0].price > 0 {
        ctx.sell(ob.bids[0].price, 持仓.available)
    } else if 持仓.qty == 0 && ob.asks[0].price > 0 {
        if !资金足够(实例, ctx, ob.asks[0].price)? {
            已尝试.set(true);
            return Ok(());
        }
        ctx.buy(ob.asks[0].price, 实例.买入股数)
    } else {
        return Ok(());
    };
    // 模拟拒单另有 on_trade_error 回报，避免在下一笔行情重复提交。
    已尝试.set(true);
    在途单号.set(结果.ok());
    Ok(())
}

/// 成交触发的买入规则也可随 DLL 热更新，股数仍从传入的策略实例读取。
pub(super) fn 按成交报单(实例: &盘口演示, ctx: &Context<'_>, trade: &Trade<'_>) -> R {
    if !可报单(实例, ctx) || 仓位.get().qty != 0 {
        return Ok(());
    }
    let price = *trade.trade_price;
    if price <= 0 || !trade.orderbook().is_some_and(|b| b.phase == Phase::Morning) {
        return Ok(());
    }
    已尝试.set(true);
    if !资金足够(实例, ctx, price)? {
        return Ok(());
    }
    // 用本证券的事件号标记委托，便于追查触发报单的行情。
    let 请求 = OrderRequest {
        symbol: trade.symbol,
        side: Side::Buy,
        price,
        qty: 实例.买入股数,
        client_tag: ctx.event.seq,
    };
    在途单号.set(ctx.submit_order(&请求).ok());
    Ok(())
}

/// 热更新时可单独调整撤单条件。只用宿主订单号查询当前策略的在途委托。
pub(super) fn 按快照撤单(实例: &盘口演示, ctx: &Context<'_>, quote: &QuoteRow<'_>) -> R {
    let Some(id) = 在途单号.get() else {
        return Ok(());
    };
    let 单 = ctx
        .get_order(id)
        .ok_or_else(|| format!("策略 {} 未找到在途单 {id}", 实例.get_strategy_name()))?;
    // 对手价已经超出限价时撤掉剩余数量。
    let 偏离 = match 单.request.side {
        Side::Buy => *quote.ask_prices[0] > 单.request.price,
        Side::Sell => *quote.bid_prices[0] > 0 && *quote.bid_prices[0] < 单.request.price,
    };
    if 偏离 && 单.filled < 单.request.qty {
        // 失败原因由 on_trade_error 处理。发出请求后等待回报，避免重复撤单。
        在途单号.set(None);
        let _ = ctx.cancel_order(id);
    }
    Ok(())
}
