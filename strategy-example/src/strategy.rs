use std::{
    cell::Cell,
    io::Write,
    sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
};
use tick_api::prelude::*;

pub struct 盘口演示 {
    买入股数: i64,
    交易日: AtomicU32,
    成交笔数: AtomicU64,
    市场撤单数: AtomicU64,
}

pub static 策略: 盘口演示 = 盘口演示 {
    买入股数: 100,
    交易日: AtomicU32::new(0),
    成交笔数: AtomicU64::new(0),
    市场撤单数: AtomicU64::new(0),
};

// 每个工作线程只保存当前股票的值，不跨回调保存行情和盘口引用。
thread_local! {
    static 已尝试: Cell<bool> = const {Cell::new(false)};
    static 在途单号: Cell<Option<u64>> = const {Cell::new(None)};
    static 仓位: Cell<Position> = const { Cell::new(Position{qty:0,available:0}) };
    static 撤回股数: Cell<i64> = const { Cell::new(0) };
    static 成交数: Cell<u64> = const {Cell::new(0)};
    static 撤单数: Cell<u64> = const {Cell::new(0)};
}

impl 盘口演示 {
    /// 本例每股每天只在早盘尝试一次，过滤后才查询盘口。
    fn 可报单(&self, ctx: &Context<'_>) -> bool {
        !已尝试.get() && (93_000_000..113_000_000).contains(&ctx.event.time)
    }

    /// 同一策略的多只股票共享资金。每股只检查一次，实际可用余额仍以宿主受理时为准。
    fn 资金足够(&self, ctx: &Context<'_>, 价格: i64) -> R<bool> {
        let 资金 = ctx.get_account().ok_or("未取得资金")?;
        Ok(资金.available >= 价格.saturating_mul(self.买入股数))
    }

    /// 逐笔主动查询和独立盘口推送共用决策，按买一卖出隔夜持仓，空仓时按卖一买入。
    fn 按盘口报单(&self, ctx: &Context<'_>, ob: &OrderBookView) -> R {
        let 持仓 = 仓位.get();
        let 结果 = if 持仓.available > 0 && ob.bids[0].price > 0 {
            ctx.sell(ob.bids[0].price, 持仓.available)
        } else if 持仓.qty == 0 && ob.asks[0].price > 0 {
            if !self.资金足够(ctx, ob.asks[0].price)? {
                已尝试.set(true);
                return Ok(());
            }
            ctx.buy(ob.asks[0].price, self.买入股数)
        } else {
            return Ok(());
        };
        // 模拟拒单另有 on_trade_error 回报，避免在下一笔行情重复提交。
        已尝试.set(true);
        在途单号.set(结果.ok());
        Ok(())
    }
}

impl Strategy for 盘口演示 {
    /// 必填。名称用于区分策略账户，热更新时保持不变。
    fn get_strategy_name(&self) -> &'static str {
        "盘口演示"
    }

    /// 模拟初始资金按元填写。省略此方法时同样默认 50 万元，热更新不重新开户。
    fn initial_cash(&self) -> i64 {
        500_000
    }

    /// 每次加载都检查策略参数，返回错误可拒绝加载。
    fn on_load(&self, _ctx: &Context<'_>) -> R {
        if self.买入股数 <= 0 {
            return Err("买入股数必须大于零".into());
        }
        Ok(())
    }

    /// 首次挂载为空。更新时按保存顺序恢复两个计数，长度不符则退回旧库。
    fn on_mount(&self, ctx: &Context<'_>) -> R {
        let data = ctx.mounted_data();
        if data.is_empty() {
            return Ok(());
        }
        if data.len() != 16 {
            return Err("示例策略挂载长度不匹配".into());
        }
        self.成交笔数
            .store(u64::from_le_bytes(data[..8].try_into()?), Relaxed);
        self.市场撤单数
            .store(u64::from_le_bytes(data[8..].try_into()?), Relaxed);
        Ok(())
    }

    /// 仅首次启动时清空全期统计，热更新不会重复调用。
    fn on_init(&self, _ctx: &Context<'_>) -> R {
        self.成交笔数.store(0, Relaxed);
        self.市场撤单数.store(0, Relaxed);
        Ok(())
    }

    /// 每天一次，在所有股票开始前设置当日共享信息。
    fn on_day_start(&self, ctx: &Context<'_>) -> R {
        self.交易日.store(ctx.event.date, Relaxed);
        Ok(())
    }

    /// 每股每天一次。复用线程前清理上一只股票的数据，并查询隔夜持仓。
    fn on_symbol_start(&self, ctx: &Context<'_>) -> R {
        已尝试.set(false);
        在途单号.set(None);
        成交数.set(0);
        撤单数.set(0);
        撤回股数.set(0);
        仓位.set(ctx.get_position().ok_or("未取得持仓")?);
        Ok(())
    }

    /// 市场委托。先看原始申报量，再用 order.orderbook() 查询同一事件的十档。
    fn on_order(&self, ctx: &Context<'_>, order: &Order<'_>) -> R {
        if !self.可报单(ctx) || *order.order_qty <= 0 {
            return Ok(());
        }
        let Some(ob) = order.orderbook() else {
            return Ok(());
        };
        self.按盘口报单(ctx, ob)
    }

    /// 只开 orderbook 也能在此交易。若同一事件的逐笔回调已尝试过，下方检查可避免重复报单。
    fn on_orderbook(&self, ctx: &Context<'_>, ob: &OrderBookView) -> R {
        if !self.可报单(ctx) || ob.phase != Phase::Morning {
            return Ok(());
        }
        self.按盘口报单(ctx, ob)
    }

    /// 市场成交。若尚未报单，演示按成交价提交带事件号标签的限价买单。
    fn on_trade(&self, ctx: &Context<'_>, trade: &Trade<'_>) -> R {
        if !self.可报单(ctx) || 仓位.get().qty != 0 {
            return Ok(());
        }
        let price = *trade.trade_price;
        if price <= 0 || !trade.orderbook().is_some_and(|b| b.phase == Phase::Morning) {
            return Ok(());
        }
        已尝试.set(true);
        if !self.资金足够(ctx, price)? {
            return Ok(());
        }
        let 请求 = OrderRequest {
            symbol: trade.symbol,
            side: Side::Buy,
            price,
            qty: self.买入股数,
            client_tag: ctx.event.seq,
        };
        在途单号.set(ctx.submit_order(&请求).ok());
        Ok(())
    }

    /// 市场撤单。沪市 D 和深市 C 共用此入口，cancel.orderbook() 可查撤单后的十档。
    fn on_cancel(&self, _ctx: &Context<'_>, cancel: &Cancel<'_>) -> R {
        if *cancel.order_id != 0 {
            撤单数.set(撤单数.get() + 1);
        }
        Ok(())
    }

    /// 原始快照。查询自己的在途单，若对手价已经超出限价，撤掉未成交余量。
    fn on_quote(&self, ctx: &Context<'_>, quote: &QuoteRow<'_>) -> R {
        let Some(id) = 在途单号.get() else {
            return Ok(());
        };
        let 单 = ctx.get_order(id).ok_or("未找到在途单")?;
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

    /// 自己的订单状态。受理和部分成交继续跟踪，终态清除单号。filled 是累计成交股数。
    fn on_order_update(&self, _ctx: &Context<'_>, order: &OrderUpdate) -> R {
        在途单号.set(match order.status {
            OrderStatus::Accepted | OrderStatus::Partial => Some(order.order_id),
            OrderStatus::Filled | OrderStatus::Cancelled | OrderStatus::Rejected => None,
        });
        Ok(())
    }

    /// 自己的单次成交。fill.qty 是本笔增量，一张委托可产生多笔成交。
    fn on_execution(&self, _ctx: &Context<'_>, fill: &Execution) -> R {
        if fill.qty > 0 {
            成交数.set(成交数.get() + 1);
        }
        Ok(())
    }

    /// 自己的撤单成功。cancelled 是实际撤回的股数，日终自动撤余也会触发。
    fn on_cancel_update(&self, _ctx: &Context<'_>, cancel: &CancelUpdate) -> R {
        撤回股数.set(撤回股数.get() + cancel.cancelled);
        Ok(())
    }

    /// 持仓回报是最新快照，直接覆盖总持股。下单卖出应使用 available。
    fn on_position(&self, _ctx: &Context<'_>, position: &Position) -> R {
        仓位.set(*position);
        Ok(())
    }

    /// 资金回报属于整个策略账户，检查可用和冻结金额，不能将不同股票的余额相加。
    fn on_account(&self, _ctx: &Context<'_>, account: &Account) -> R {
        if account.available < 0 || account.frozen < 0 {
            return Err("模拟账户资金异常".into());
        }
        Ok(())
    }

    /// 模拟交易错误。错误码 1 为拒单，2 为撤单失败，记录股票、订单号和原因。
    fn on_trade_error(&self, ctx: &Context<'_>, error: &TradeError) -> R {
        eprintln!(
            "{} 订单 {} 交易错误 {}",
            ctx.event.symbol, error.order_id, error.error_code
        );
        Ok(())
    }

    /// 本股结算完毕。归并线程内计数，仅对尝试过交易的股票展示结果。
    fn on_symbol_end(&self, ctx: &Context<'_>) -> R {
        let 股票 = ctx.event.symbol;
        self.成交笔数.fetch_add(成交数.get(), Relaxed);
        self.市场撤单数.fetch_add(撤单数.get(), Relaxed);
        if 已尝试.get() {
            println!(
                "股票结束推送：{股票}，成交 {} 笔，撤回 {} 股，期末持仓 {} 股",
                成交数.get(),
                撤回股数.get(),
                仓位.get().qty
            );
        }
        Ok(())
    }

    /// 全部股票结束后读取全期汇总，此时没有工作线程继续写入。
    fn on_day_end(&self, _ctx: &Context<'_>) -> R {
        eprintln!(
            "截至 {}，策略累计成交 {} 笔，收到市场撤单 {} 笔",
            self.交易日.load(Relaxed),
            self.成交笔数.load(Relaxed),
            self.市场撤单数.load(Relaxed)
        );
        Ok(())
    }

    /// 更新前将两个计数按小端顺序交给宿主，保留本地数据以便回退。
    fn on_reload_before(&self, ctx: &Context<'_>) -> R {
        let mut data = [0u8; 16];
        data[..8].copy_from_slice(&self.成交笔数.load(Relaxed).to_le_bytes());
        data[8..].copy_from_slice(&self.市场撤单数.load(Relaxed).to_le_bytes());
        ctx.save_state(&data)
    }

    /// 日内更新后不会再收到当天的 on_day_start，用更新事件恢复当前日期。
    fn on_reload_after(&self, ctx: &Context<'_>) -> R {
        self.交易日.store(ctx.event.date, Relaxed);
        Ok(())
    }

    /// 卸载前刷出输出缓冲。如果策略启动了后台线程，也应在这里停止并等待它们退出。
    fn on_unload(&self, _ctx: &Context<'_>) -> R {
        std::io::stdout().flush()?;
        Ok(())
    }
}
