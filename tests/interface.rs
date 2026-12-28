use tick_api::prelude::*;

// 接收借用委托，用来验证可选回调注册。
fn order(_: &Context<'_>, _: &OrderRow<'_>) -> R {
    Ok(())
}
// 初始化接口测试所需的状态。
fn init(_: &Context<'_>) -> R {
    Ok(())
}
// 接收独立的策略成交回报。
fn fill(_: &Context<'_>, _: &Execution) -> R {
    Ok(())
}

tick_api::export_strategy! {
    name: "接口样本",
    lifecycle: { on_init: init },
    market: { on_order: order },
    trade: { on_execution: fill },
}

// 验证可选回调不生成空处理器。
#[test]
fn optional_callbacks() {
    assert_eq!(
        get_api_version().as_bytes(),
        env!("CARGO_PKG_VERSION").as_bytes()
    );
    assert_eq!(get_strategy_name().as_bytes(), "接口样本".as_bytes());
    let a = unsafe { &*tick_plugin() };
    assert!(a.market.on_order.is_some());
    assert!(a.market.on_cancel.is_none());
    assert!(a.trade.on_execution.is_some());
    assert!(a.trade.on_order_update.is_none());
    assert!(a.lifecycle.on_day_end.is_none());
}
// 验证两市撤单借用对应母单不复制。
#[test]
fn cancel_identity() -> R {
    let raw = b"600000.SH,600000,20260105,093001000,123,56,D,B,124600,100";
    let sh = OrderRow::parse(raw)?;
    let d = CancelRow::from_sh(&sh).unwrap();
    assert_eq!(d.side, b'B');
    assert_eq!(
        d.order_id.as_bytes().as_ptr(),
        sh.order_id.as_bytes().as_ptr()
    );
    for (a, b, side) in [(81, 0, b'S'), (0, 81, b'B')] {
        let bytes = format!("000001.SZ,000001,20260105,093001000,99,C,0,,0,300,{a},{b}");
        let sz = TradeRow::parse(bytes.as_bytes())?;
        let d = CancelRow::from_sz(&sz).unwrap();
        assert_eq!(d.side, side);
        assert_eq!(d.order_id.to_value()?, 81);
        assert_eq!(d.qty.as_bytes().as_ptr(), sz.trade_qty.as_bytes().as_ptr());
    }
    Ok(())
}
