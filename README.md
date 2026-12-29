# tick-api

回测宿主和策略动态库共用的 Rust 接口。使用英文类型、字段和方法名，接口语义与交易单位写在中文注释中。版本取自本库的 Cargo 包版本。宿主、策略必须面向相同平台和架构，并使用兼容的构建配置。修改跨库布局或调用约定时须同步升级本库版本并重新编译两端。

## 编译示例

示例的 [lib.rs](strategy-example/src/lib.rs) 导出动态库入口，[mod.rs](strategy-example/src/strategy/mod.rs) 保存状态并接收回调，[logic.rs](strategy-example/src/strategy/logic.rs) 用独立函数接收 `&盘口演示`。只改交易规则时，修改这些函数后重新编译并热替换同名库即可。旧库通过 `on_reload_before` 保存累计计数，新库通过 `on_mount` 恢复，资金和持仓由宿主保留。

在 tick-api 根目录运行 `cargo build --release -p strategy-example`，Windows 生成 `target/release/strategy_example.dll`，Linux 生成 `target/release/libstrategy_example.so`。在同级 tick-backtest 目录中可执行以下命令。

```powershell
cargo run --release -- 20260105 600000.SH 000001.SZ --strategy ../tick-api/target/release/strategy_example.dll
```

## 建立策略

在策略的 Cargo.toml 中配置动态库。下例假定策略项目和 tick-api 在同一目录下。

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
tick-api = { path = "../tick-api" }
```

在 src/lib.rs 中定义策略结构体，实现 [Strategy](src/strategy.rs)。只需实现唯一的 `get_strategy_name` 和需要的回调，其他回调默认返回 `Ok(())`。策略端只需导出 `strategy_plugin()`，名称由策略实例提供。宿主和动态库应使用同一版本的 tick-api，旧版动态库需要重新编译。

```rust
use tick_api::prelude::*;

struct 盘口观察;
static 策略: 盘口观察 = 盘口观察;

impl Strategy for 盘口观察 {
    /// 同一宿主内唯一，热更新前后保持不变。
    fn get_strategy_name(&self) -> &'static str {
        "盘口观察"
    }

    /// 可选。独立模拟账户以元为单位，省略此方法默认使用 500_000。
    fn initial_cash(&self) -> i64 {
        800_000
    }

    /// 只订阅实时盘口也能直接读取十档，盘口变化时才会进入这里。
    fn on_orderbook(&self, ctx: &Context, book: &OrderBookView) -> R {
        let _买一 = (ctx.event.symbol, book.bids[0].price, book.bids[0].qty);
        let _累计成交股数 = book.total_volume;
        Ok(())
    }

    /// 直接判断委托类型与方向，只为大额限价买单读取当前买一。
    fn on_order(&self, _ctx: &Context, order: &Order) -> R {
        if order.side == Side::Buy
            && order.kind == OrderType::Limit
            && order.qty >= 1_000_000
            && let Some(book) = order.orderbook()
        {
            let _best_bid = book.bids[0];
        }
        Ok(())
    }

    /// 市场成交按原始价格和数量读取，盘口已包含当前逐笔的影响。
    fn on_trade(&self, _ctx: &Context, trade: &Trade) -> R {
        let _price = trade.price;
        let _volume = trade.orderbook().map(|book| book.total_volume);
        Ok(())
    }

    /// 分别从上下文读取交易时间、从撤单读取母单号和撤单后的十档。
    fn on_cancel(&self, ctx: &Context, cancel: &Cancel) -> R {
        let _time = ctx.event.time;
        let _order_id = cancel.id;
        let _qty = cancel.qty;
        if let Some(book) = cancel.orderbook() {
            let _best_ask = book.asks[0];
        }
        Ok(())
    }
}

/// 让公共库把策略的 Trait 实现与这个实例绑定。
#[unsafe(no_mangle)]
pub extern "C" fn strategy_plugin() -> PluginApi {
    PluginApi::new(&策略)
}
```

## 上下文和逐笔数据

每次回调只有一个 [Context](src/abi.rs)。`ctx.event` 提供当前股票、日期、时间和事件号，原始行情回调的 `ctx.raw` 提供对应的 CSV 字节，`ctx` 的其他方法用于交易和状态交接。

[Order、Trade、Cancel](src/market.rs) 直接借用宿主解码好的数值行和当前盘口。用 `order.id`、`trade.price`、`cancel.qty`、`quote.bid_prices[0]` 读取字段，三个逐笔回调均可通过 `orderbook() -> Option<&OrderBookView>` 借用当前十档。

- `order.id` 是交易所委托号，`cancel.id` 是被撤的委托号。`order.seq`、`trade.seq`、`cancel.seq` 是源文件的编号，和宿主的 `ctx.event.seq` 分开。
- 委托和撤单用 `Side::Buy`、`Side::Sell`。成交主动方用 `Aggressor::Buy`、`Aggressor::Sell`、`Aggressor::Unknown`，未标注方向的集合竞价不强行推断。
- 深市 0、2 对应 `OrderType::Limit`，1 对应 `Market`，U 对应 `OwnBest`。沪市 A 表示新增挂量，按限价入簿，数量可能只是主动成交后的余量。D 和 C 撤单都走 `on_cancel`，状态行不进入 `on_order`。
- [OrderRow、TradeRow、CancelRow、QuoteRow](src/rows.rs) 是可以复制的纯值。回调参数直接写 `&Order`、`&Trade`、`&Cancel` 和 `&Quote`。跨回调保留字段时写 `let id = order.id;`，确实需要整行时可写 `let saved: OrderRow = *order.row;`。行引用、盘口引用及原始字节只在当前回调有效。

只需要合成盘口时，在宿主的 `[[strategies]]` 条目中这样填写。

```toml
tick = []
quote = []
orderbook = ["realtime"]
```

- `tick` 可独立选取 `"order"`、`"trade"`、`"cancel"`。沪市 D、深市 C 都只发给 `on_cancel`。策略自己的撤单回报走 `on_cancel_update`。
- `quote = ["3s"]` 接收原始行情快照。三个数组只接受列出的英文值，空数组或省略表示不订阅该组。
- `orderbook = ["realtime"]` 开启独立的 `on_orderbook` 回调及逐笔内查询。首个逐笔盘口、十档或成交统计变化、交易阶段变化以及收盘结算产生的新状态都会推送。相同毫秒的不同状态依次回调，未改变盘口的成交回报和原始快照不会重复推送。
- 同一策略同时订阅原行和盘口时，先收到已更新的原行回调，再收到变化的盘口。二者的 `ctx.event.seq` 相同，查询和推送共用当次事件的十档。盘口回调的 `ctx.raw` 为空。关闭盘口或证券不支持时，查询返回 `None`，没有盘口回调。不要跨回调保留引用。

从 0.6 升到 0.7.0 时，宿主与策略动态库都要重新编译。宿主按引用把同一份数值行传给各策略。DLL 无须再解析 CSV，原始字节仍可用 `ctx.raw.as_bytes()` 读取。

## 回调约定

- [C 接口](src/abi.rs) 自动公开 `get_api_version()`，值来自 tick-api 的 Cargo 版本。宿主先校验版本，再调用 `strategy_plugin()` 读取函数表和同一实例的名称。无需单独导出名称函数，也无需读取策略源码。
- 生命周期方法接收 `&self, ctx: &Context`。行情与交易方法另接收下表列出的类型引用，均返回 `R`。默认方法也会被调用。公共库将成功、业务错误、可捕获的 panic 分别转换为 0、−1、−2。不得让异常越过动态库边界。
- 同一处理器可同时接收多只股票。上下文和行情字段仅在同步回调期间有效，不保存地址或交给后台线程。跨回调保存已转换的整数、股票代码或自行复制的内容。共享统计需要同步。各股票的 `ctx.event.seq` 独立递增，不能据此推断跨股票时序。
- `ctx.event.date` 为 YYYYMMDD，`ctx.event.time` 为 HHMMSSmmm。原始行情和市场撤单可用 `ctx.raw.as_bytes()` 借用 CSV 行。价格、数量解析失败时数值为 0。快照可用 `quote.valid(Quote::PRICE | Quote::DEPTH)` 检查价格和十档。非法证券代码、非空非法编号、方向不明的新增或撤单会报错。参见 [字段类型与样本](src/rows.rs)。
- [合成盘口](src/market.rs) 和 [交易回报](src/trade.rs) 使用已计算的值。价格与账户金额以万分之一元计，数量为股，空档为零。盘口总成交额用 `total_amount()` 还原为 i128。原始 CSV 中的金额沿用文件单位。

| 分组 | 回调 | 参数 | 含义 |
|---|---|---|---|
| market | on_order | Order | 市场新增委托 |
| market | on_trade | Trade | 市场逐笔成交 |
| market | on_cancel | Cancel | 沪市 D、深市 C，方向为 Side::Buy 或 Side::Sell |
| market | on_quote | QuoteRow | 原始行情快照 |
| market | on_orderbook | OrderBookView | 逐笔合成的实时盘口，含十档和成交统计 |
| trade | on_order_update | OrderUpdate | 策略委托状态和累计成交数 |
| trade | on_execution | Execution | 策略本次成交 |
| trade | on_cancel_update | CancelUpdate | 策略撤单成功的数量 |
| trade | on_position | Position | 总持仓、可卖股数和最早未平仓买入日 |
| trade | on_account | Account | 当前策略的可用及冻结资金 |
| trade | on_trade_error | TradeError | 策略交易请求失败 |

## 初始资金和行情订阅

`Strategy::initial_cash(&self) -> i64` 只设置首次模拟开户的本金，单位是整数元。账户回报沿用万分之一元。热更新保留原本金、资金和库存。各 DLL 的市场和数据开关在宿主的 [config.toml](../tick-backtest/config.toml) 中按 `[[strategies]]` 分开设置。

## 下单与挂载

- 在个股交易会话中用 `ctx.buy(price, qty)`、`ctx.sell(price, qty)` 或 `ctx.submit_order(&request)` 提交限价委托。使用返回的订单号调用 `ctx.cancel_order(id)` 和 `ctx.get_order(id)`。持仓和资金分别调用 `ctx.get_position()`、`ctx.get_account()`。全局钩子没有个股会话。
- `ctx.buy_by_weight(price, 0.1, 15)?` 以日初净值的 10% 为目标，按限价向下取整到 100 股。日初剩余预算或可用资金不足时整单拒绝，当天卖出不增加预算。第三个参数限制本策略当天已受理买单数，传 0 取消次数限制。撤单释放剩余冻结金额，已用次数保留。
- `ctx.get_position().map(|p| p.open_date)` 是按先进先出计算的最早未平仓买入日，格式 YYYYMMDD，空仓为 0。
- 首次调用顺序为 on_load → on_mount（空数据）→ on_init。交易日由 on_day_start 与 on_day_end 包围，个股由 on_symbol_start 与 on_symbol_end 包围。更新发生在股票之间，不会重放已经执行的日初钩子。
- 更新顺序为新库 on_load → 旧库 on_reload_before → 新库 on_mount → 新库 on_reload_after → 旧库 on_unload。旧库用 `ctx.save_state(bytes)?` 交给宿主一份字节副本。新库在 on_mount 中从 `ctx.mounted_data()` 读取并恢复。不要传裸指针或容器内存。格式由同名策略约定。挂载失败时宿主继续使用旧库，保存时应保留原状态。
- on_unload 返回前须停止并等待策略创建的后台线程。动态库与宿主同进程运行，只加载可信代码。完整策略见 [strategy-example](strategy-example/src/strategy/mod.rs)。
