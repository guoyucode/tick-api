use tick_api::{
    abi::{self, HostApi, Lifecycle},
    prelude::*,
};

// 只实现名称，其他所有回调均使用默认实现。
struct Sample;
impl Strategy for Sample {
    /// 验证名称可以使用 UTF-8。
    fn get_strategy_name(&self) -> &'static str {
        "接口样本"
    }
}

/// 验证默认方法与版本，原始行和交易回报均可直接通过 C 函数表调用。
#[test]
fn default_callbacks() -> R {
    let api = PluginApi::new(&Sample);
    assert_eq!(
        abi::api_version().as_bytes(),
        env!("CARGO_PKG_VERSION").as_bytes()
    );
    assert_eq!(api.get_strategy_name(), "接口样本");
    assert_eq!(api.initial_cash(), 500_000);
    // 模拟没有开启盘口、没有交易会话的宿主。
    let host = HostApi {
        submit: no_order,
        buy_by_weight: weighted_order,
        cancel: no_cancel,
        order: no_query,
        position: no_position,
        account: no_funds,
        save: no_save,
    };
    let raw = b"600000.SH,600000,20260105,093001000,123,56,A,B,124600,100";
    let row = OrderRow::parse(raw)?;
    let event = abi::Event {
        symbol: row.symbol,
        date: 20260105,
        time: 93001000,
        seq: 1,
    };
    // SAFETY: 测试函数不使用句柄，所有借用均在本测试作用域中。
    unsafe {
        let ctx = Context::new(&host, std::ptr::null(), event, raw, &[]);
        assert_eq!(ctx.buy_by_weight(124600, 0.1, 15)?, 99);
        let order = Order::new(&row, None);
        assert!(order.orderbook().is_none());
        assert!(std::ptr::eq(order.row, &row));
        assert_eq!((api.lifecycle)(api.instance, &ctx, Lifecycle::Init), 0);
        assert_eq!((api.market.on_order)(api.instance, &ctx, &row, None), 0);
        // 未重写 on_orderbook 的策略使用默认实现，传递的是合成数据，原始字节留空。
        let book_ctx = Context::new(&host, std::ptr::null(), event, &[], &[]);
        let book = OrderBookView {
            symbol: row.symbol,
            phase: Phase::Morning,
            prev_close: 0,
            open_price: 0,
            high_price: 0,
            low_price: 0,
            last_price: 0,
            close_price: 0,
            total_volume: 0,
            amount_parts: [0; 2],
            bids: [Level::default(); 10],
            asks: [Level::default(); 10],
        };
        assert_eq!((api.market.on_orderbook)(api.instance, &book_ctx, &book), 0);
        assert_eq!(
            (api.trade.on_account)(api.instance, &ctx, &Account::default()),
            0
        );
    }
    Ok(())
}

use std::ffi::c_void;
/// 模拟没有报单通道。
unsafe extern "C" fn no_order(_: *const c_void, _: &OrderRequest) -> u64 {
    0
}
/// 核对按权重报单的参数顺序、单位和订单号。
unsafe extern "C" fn weighted_order(_: *const c_void, price: i64, weight: f64, max: u32) -> u64 {
    if (price, weight, max) == (124600, 0.1, 15) {
        99
    } else {
        0
    }
}
/// 模拟没有可撤委托。
unsafe extern "C" fn no_cancel(_: *const c_void, _: u64) -> bool {
    false
}
/// 拒绝查询且不填充委托输出。
unsafe extern "C" fn no_query(_: *const c_void, _: u64, _: *mut OrderUpdate) -> bool {
    false
}
/// 模拟没有持仓查询通道。
unsafe extern "C" fn no_position(_: *const c_void, _: *mut Position) -> bool {
    false
}
/// 模拟没有资金查询通道。
unsafe extern "C" fn no_funds(_: *const c_void, _: *mut Account) -> bool {
    false
}
/// 在更新前钩子以外拒绝保存挂载数据。
unsafe extern "C" fn no_save(_: *const c_void, _: BytesRef<'_>) -> bool {
    false
}

/// 三类回调参数都能直接读字段，也能作为原行引用传给已有函数，不复制行数据。
#[test]
fn market_events_deref_to_borrowed_rows() -> R {
    let order_row = OrderRow::parse(b"600000.SH,600000,20260105,093001000,123,56,A,B,124600,100")?;
    let order = Order::new(&order_row, None);
    let borrowed: &OrderRow = &order;
    assert!(std::ptr::eq(borrowed, order.row));
    assert_eq!(order.id, 56);

    let trade_row =
        TradeRow::parse(b"000001.SZ,000001,20260105,093001010,99,0,0,B,114300,100,1,3")?;
    let trade = Trade::new(&trade_row, None);
    let borrowed: &TradeRow = &trade;
    assert!(std::ptr::eq(borrowed, trade.row));
    assert_eq!(trade.price, 114300);

    let withdrawal =
        Tick::parse_order(b"600000.SH,600000,20260105,093001020,124,56,D,B,124600,80")?;
    let Tick::Cancel(cancel_row) = withdrawal else {
        panic!("应为撤单")
    };
    let cancel = Cancel::new(&cancel_row, None);
    let borrowed: &CancelRow = &cancel;
    assert!(std::ptr::eq(borrowed, cancel.row));
    assert_eq!(cancel.qty, 80);
    assert_eq!(cancel.id, order.id);
    Ok(())
}

/// 两市撤单走同一数值接口，事件序号与原委托号不混用。
#[test]
fn cancel_identity() -> R {
    let Tick::Cancel(d) =
        Tick::parse_order(b"600000.SH,600000,20260105,093001000,123,56,D,B,124600,100")?
    else {
        panic!("沪市未识别撤单")
    };
    assert_eq!(
        (d.seq, d.id, d.side, d.price, d.qty),
        (123, 56, Side::Buy, 124600, 100)
    );
    for (a, b, side) in [(81, 0, Side::Sell), (0, 81, Side::Buy)] {
        let bytes = format!("000001.SZ,000001,20260105,093001000,99,C,0,,0,300,{a},{b}");
        let Tick::Cancel(c) = Tick::parse_trade(bytes.as_bytes())? else {
            panic!("深市未识别撤单")
        };
        assert_eq!(
            (c.seq, c.id, c.side, c.price, c.qty),
            (99, 81, side, 0, 300)
        );
    }
    assert!(Tick::parse_trade(b"000001.SZ,000001,20260105,93000000,99,C,0,,0,300,1,2").is_err());
    Ok(())
}
