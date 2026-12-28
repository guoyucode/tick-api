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
    assert_eq!(strategy_name(&Sample).as_bytes(), "接口样本".as_bytes());
    // 模拟没有开启盘口、没有交易会话的宿主。
    let host = HostApi {
        orderbook: no_book,
        submit: no_order,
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
        assert!(ctx.orderbook().is_none());
        assert_eq!((api.lifecycle)(api.instance, &ctx, Lifecycle::Init), 0);
        assert_eq!((api.market.on_order)(api.instance, &ctx, &row), 0);
        assert_eq!(
            (api.trade.on_account)(api.instance, &ctx, &Account::default()),
            0
        );
    }
    Ok(())
}

use std::ffi::c_void;
/// 关闭盘口时宿主返回空指针。
unsafe extern "C" fn no_book(_: *const c_void) -> *const OrderBookView {
    std::ptr::null()
}
/// 模拟没有报单通道。
unsafe extern "C" fn no_order(_: *const c_void, _: &OrderRequest) -> u64 {
    0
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
