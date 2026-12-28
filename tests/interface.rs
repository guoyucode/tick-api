use tick_api::prelude::*;

fn order(_: &Context<'_>, _: &逐笔委托<'_>) -> R {
    Ok(())
}
fn init(_: &Context<'_>) -> R {
    Ok(())
}
fn fill(_: &Context<'_>, _: &成交回报) -> R {
    Ok(())
}

tick_api::export_strategy! {
    name: "接口样本",
    lifecycle: { on_init: init },
    market: { on_order: order },
    trade: { on_execution: fill },
}

#[test]
fn 可选回调不生成空处理器() {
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
#[test]
fn 两市撤单借用对应母单不复制() -> R {
    let raw = b"600000.SH,600000,20260105,093001000,123,56,D,B,124600,100";
    let sh = 逐笔委托::解析(raw)?;
    let d = 逐笔撤单::沪市(&sh).unwrap();
    assert_eq!(d.方向, b'B');
    assert_eq!(
        d.交易所委托号.as_bytes().as_ptr(),
        sh.交易所委托号.as_bytes().as_ptr()
    );
    for (a, b, side) in [(81, 0, b'S'), (0, 81, b'B')] {
        let bytes = format!("000001.SZ,000001,20260105,093001000,99,C,0,,0,300,{a},{b}");
        let sz = 逐笔成交::解析(bytes.as_bytes())?;
        let d = 逐笔撤单::深市(&sz).unwrap();
        assert_eq!(d.方向, side);
        assert_eq!(d.交易所委托号.to_value()?, 81);
        assert_eq!(d.数量.as_bytes().as_ptr(), sz.成交数量.as_bytes().as_ptr());
    }
    Ok(())
}
