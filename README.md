# tick-api

回测宿主和策略动态库共用的 Rust 接口。使用英文类型、字段和方法名，接口语义与交易单位写在中文注释中。版本取自本库的 Cargo 包版本。宿主、策略必须面向相同平台和架构，并使用兼容的构建配置。修改跨库布局或调用约定时须同步升级本库版本并重新编译两端。

## 建立策略

在策略的 Cargo.toml 中配置动态库。下例假定策略项目和 tick-api 在同一目录下。

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
tick-api = { path = "../tick-api" }
```

在 src/lib.rs 中只注册需要的函数。只有策略名称必填，在同一进程中必须唯一。分组按 lifecycle、market、trade 顺序填写，任一组均可省略。

```rust
use tick_api::prelude::*;

/// 仅在买单到达时转换数量，其他字段不做数值转换。
fn inspect_order(ctx: &Context<'_>, row: &OrderRow<'_>) -> R {
    if row.order_code.as_bytes() == b"B" && row.order_qty.to_value()? >= 1_000_000 {
        // 需要时主动获取当前股票的合成十档。未启用盘口时返回 None。
        let _book = ctx.orderbook();
    }
    Ok(())
}

/// 被动接收每次盘口变化，直接使用已经合成的数值。
fn inspect_book(ctx: &Context<'_>, book: &OrderBookView) -> R {
    let _best_bid = (ctx.event.symbol, book.bids[0].price, book.bids[0].qty);
    Ok(())
}

tick_api::export_strategy! {
    name: "盘口观察",
    market: { on_order: inspect_order, on_orderbook: inspect_book },
}
```

## 回调约定

- [导出宏](src/macros.rs) 提供三个 C 符号。宿主先取 `get_api_version()` 和 `get_strategy_name()`，校验后用 `tick_plugin()` 读取函数表。Rust 直接调用 `tick_api::get_api_version()` 也能取得同一版本。策略自己的包版本不参与判断。
- [生命周期](src/abi.rs) 使用 `fn(&Context<'_>) -> R`。行情和交易回报增加第二个参数，为下表的结构引用。未注册项为空。宏将成功、业务错误、可捕获的 panic 分别转换为 0、−1、−2。不得让异常越过动态库边界。
- 同一处理器可同时接收多只股票。上下文和行情字段仅在同步回调期间有效，不保存地址或交给后台线程。跨回调保存已转换的整数、股票代码或自行复制的内容。共享统计需要同步。各股票的 `ctx.event.seq` 独立递增，不能据此推断跨股票时序。
- `ctx.event.date` 为 YYYYMMDD，`ctx.event.time` 为 HHMMSSmmm。原始行情和市场撤单可用 `ctx.raw.as_bytes()` 借用 CSV 行。证券代码直接取值，其余原始字段用 `.as_bytes()` 或 `.to_value()?`。参见 [字段类型与样本](src/rows.rs)。
- [合成盘口](src/market.rs) 和 [交易回报](src/trade.rs) 使用已计算的值。价格与账户金额以万分之一元计，数量为股，空档为零。盘口总成交额用 `total_amount()` 还原为 i128。原始 CSV 中的金额沿用文件单位。

| 分组 | 回调 | 参数 | 含义 |
|---|---|---|---|
| market | on_order | OrderRow | 市场新增委托 |
| market | on_trade | TradeRow | 市场逐笔成交 |
| market | on_cancel | CancelRow | 沪市 D、深市 C，方向为 ASCII B 或 S |
| market | on_quote | QuoteRow | 原始行情快照 |
| market | on_orderbook | OrderBookView | 当前合成十档和成交统计 |
| trade | on_order_update | OrderUpdate | 策略委托状态和累计成交数 |
| trade | on_execution | Execution | 策略本次成交 |
| trade | on_cancel_update | CancelUpdate | 策略撤单成功的数量 |
| trade | on_position | Position | 当前股票总持仓和可卖股数 |
| trade | on_account | Account | 当前策略的可用及冻结资金 |
| trade | on_trade_error | TradeError | 策略交易请求失败 |

## 下单与挂载

- 在个股交易会话中用 `ctx.buy(price, qty)`、`ctx.sell(price, qty)` 或 `ctx.submit_order(&request)` 提交限价委托。使用返回的订单号调用 `ctx.cancel_order(id)` 和 `ctx.get_order(id)`。持仓和资金分别调用 `ctx.get_position()`、`ctx.get_account()`。全局钩子没有个股会话。
- 首次调用顺序为 on_load → on_mount（空数据）→ on_init。交易日由 on_day_start 与 on_day_end 包围，个股由 on_symbol_start 与 on_symbol_end 包围。更新发生在股票之间，不会重放已经执行的日初钩子。
- 更新顺序为新库 on_load → 旧库 on_reload_before → 新库 on_mount → 新库 on_reload_after → 旧库 on_unload。旧库用 `ctx.save_state(bytes)?` 交给宿主一份字节副本。新库在 on_mount 中从 `ctx.mounted_data()` 读取并恢复。不要传裸指针或容器内存。格式由同名策略约定。挂载失败时宿主继续使用旧库，保存时应保留原状态。
- on_unload 返回前须停止并等待策略创建的后台线程。动态库与宿主同进程运行，只加载可信代码。完整策略见 [strategy-example](../tick-backtest/strategy-example/src/lib.rs)。
