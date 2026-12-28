//! 按股票并发的示例策略。个股内串行处理逐笔，策略只在需要决策时借用当前十档。
use std::{
    cell::Cell,
    sync::atomic::{AtomicU64, Ordering},
};
use tick_api::prelude::*;

struct 盘口演示 {
    成交笔数: AtomicU64,
    市场撤单数: AtomicU64,
}

static 策略: 盘口演示 = 盘口演示 {
    成交笔数: AtomicU64::new(0),
    市场撤单数: AtomicU64::new(0),
};

// 工作线程处理完一只股票才会接收下一只。逐笔只触碰当前线程的数据，个股结束后汇总。
thread_local! {
    static 已尝试:Cell<bool> = const {Cell::new(false)};
    static 撤单数:Cell<u64> = const {Cell::new(0)};
    static 成交数:Cell<u64> = const {Cell::new(0)};
}

impl 盘口演示 {
    /// 每股每天只在早盘尝试一次，过滤时间后才查询十档。无盘口时继续等待。
    fn 尝试交易<'a>(
        &self,
        ctx: &Context<'_>,
        盘口: impl FnOnce() -> Option<&'a OrderBookView>,
    ) -> R {
        if 已尝试.get() || !(93_000_000..113_000_000).contains(&ctx.event.time) {
            return Ok(());
        }
        let Some(ob) = 盘口() else { return Ok(()) };
        if ob.phase != Phase::Morning {
            return Ok(());
        }
        // 隔夜持仓优先按买一卖出，无持仓时按卖一买入一百股。
        let 仓位 = ctx.get_position().ok_or("缺少个股交易会话")?;
        let 价格 = if 仓位.available > 0 {
            ob.bids[0].price
        } else {
            ob.asks[0].price
        };
        if 价格 <= 0 {
            return Ok(());
        }
        已尝试.set(true);
        // 示例允许余额不足的拒单，框架仍会独立投递交易回报。
        let _订单 = if 仓位.available > 0 {
            ctx.sell(价格, 仓位.available)
        } else {
            ctx.buy(价格, 100)
        };
        Ok(())
    }
}

impl Strategy for 盘口演示 {
    /// 同名策略可交接状态，模拟账户也按这个名称隔离。
    fn get_strategy_name(&self) -> &'static str {
        "盘口演示"
    }

    /// 进入新股票前清空本线程的尝试标志和计数器。
    fn on_symbol_start(&self, _ctx: &Context<'_>) -> R {
        已尝试.set(false);
        撤单数.set(0);
        成交数.set(0);
        Ok(())
    }

    /// 直接访问原单字段。只有策略实际执行查询时才生成当前十档视图。
    fn on_order(&self, ctx: &Context<'_>, order: &Order<'_>) -> R {
        self.尝试交易(ctx, || order.orderbook())
    }

    /// 市场成交也可以触发决策，读取的是该条逐笔处理后的盘口。
    fn on_trade(&self, ctx: &Context<'_>, trade: &Trade<'_>) -> R {
        self.尝试交易(ctx, || trade.orderbook())
    }

    /// 两市撤单共用一个回调，母单号直接借用 CSV 原文。
    fn on_cancel(&self, ctx: &Context<'_>, cancel: &Cancel<'_>) -> R {
        if !cancel.order_id.as_bytes().is_empty() {
            撤单数.set(撤单数.get() + 1);
        }
        self.尝试交易(ctx, || cancel.orderbook())
    }

    /// 只统计策略自身的成交回报。
    fn on_execution(&self, _ctx: &Context<'_>, _fill: &Execution) -> R {
        成交数.set(成交数.get() + 1);
        Ok(())
    }

    /// 每只股票结束后才将本线程的计数合并到累计值。
    fn on_symbol_end(&self, _ctx: &Context<'_>) -> R {
        self.成交笔数.fetch_add(成交数.get(), Ordering::Relaxed);
        self.市场撤单数.fetch_add(撤单数.get(), Ordering::Relaxed);
        Ok(())
    }

    /// 所有股票结束后输出本次进程的累计数据。
    fn on_day_end(&self, ctx: &Context<'_>) -> R {
        eprintln!(
            "示例策略 {} 累计成交 {} 笔，收到市场撤单 {} 笔",
            ctx.event.date,
            self.成交笔数.load(Ordering::Relaxed),
            self.市场撤单数.load(Ordering::Relaxed)
        );
        Ok(())
    }

    /// 用固定小端字节序交接计数，不向新库传容器地址或线程局部引用。
    fn on_reload_before(&self, ctx: &Context<'_>) -> R {
        let mut data = [0u8; 16];
        data[..8].copy_from_slice(&self.成交笔数.load(Ordering::Relaxed).to_le_bytes());
        data[8..].copy_from_slice(&self.市场撤单数.load(Ordering::Relaxed).to_le_bytes());
        ctx.save_state(&data)
    }

    /// 首次挂载没有数据。长度不符时拒绝更新，旧库保留原状态。
    fn on_mount(&self, ctx: &Context<'_>) -> R {
        let data = ctx.mounted_data();
        if data.is_empty() {
            return Ok(());
        }
        if data.len() != 16 {
            return Err("示例策略挂载长度不匹配".into());
        }
        self.成交笔数
            .store(u64::from_le_bytes(data[..8].try_into()?), Ordering::Relaxed);
        self.市场撤单数
            .store(u64::from_le_bytes(data[8..].try_into()?), Ordering::Relaxed);
        Ok(())
    }
}

/// 导出唯一名称。公共库会自动导出自己的 Cargo 版本。
#[unsafe(no_mangle)]
pub extern "C" fn get_strategy_name() -> BytesRef<'static> {
    strategy_name(&策略)
}

/// 将静态策略实例和公开的 Trait 方法绑定到 C 接口。
#[unsafe(no_mangle)]
pub extern "C" fn tick_plugin() -> PluginApi {
    PluginApi::new(&策略)
}
