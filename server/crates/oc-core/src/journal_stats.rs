//! Journal statistics (docs/ROADMAP.md → 42.5).
//!
//! Pure over a list of closed trades: no database, no clock. Open trades are
//! counted nowhere here — the journal filters them out before it calls this,
//! because an open trade has no realised net. Empty input is all zeros with
//! `count: 0`; no field is ever NaN.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TradeResult {
    pub opened_at: i64,
    pub closed_at: Option<i64>,
    /// Closed, but the import had no close-time column (43.2): counted, never
    /// placed in a hold-time statistic.
    #[serde(default)]
    pub close_time_unknown: bool,
    /// The entry time is unknown (70.26 (5)): never placed in a hold-time
    /// statistic or derived time bucket.
    #[serde(default)]
    pub entry_time_unknown: bool,
    /// The venue never said what the trade cost, so its net is a guess
    /// (70.17). Counted, never folded into a statistic as a zero.
    #[serde(default)]
    pub costs_unknown: bool,
    pub gross: f64,
    pub net: f64,
    pub r_multiple: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EquityPoint {
    pub ts: i64,
    pub net: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub count: usize,
    pub wins: usize,
    pub losses: usize,
    pub win_rate: f64,
    pub avg_win: f64,
    /// The mean losing trade, a negative number (or 0).
    pub avg_loss: f64,
    pub avg_r: f64,
    pub expectancy: f64,
    /// Gross profit over gross loss; absent when there is no losing trade.
    pub profit_factor: Option<f64>,
    pub gross: f64,
    pub net: f64,
    pub max_drawdown: f64,
    pub best: Option<f64>,
    pub worst: Option<f64>,
    /// Closed trades whose costs the venue left unsaid (70.17).
    pub costs_unknown: usize,
    pub equity: Vec<EquityPoint>,
}

impl Stats {
    pub fn empty() -> Self {
        Stats {
            count: 0,
            wins: 0,
            losses: 0,
            win_rate: 0.0,
            avg_win: 0.0,
            avg_loss: 0.0,
            avg_r: 0.0,
            expectancy: 0.0,
            profit_factor: None,
            gross: 0.0,
            net: 0.0,
            max_drawdown: 0.0,
            best: None,
            worst: None,
            costs_unknown: 0,
            equity: Vec::new(),
        }
    }
}

/// Summarise the closed trades, oldest close first. Ties keep input order, so
/// the equity curve matches the sequence the journal served.
pub fn summarize(trades: &[TradeResult]) -> Stats {
    let mut closed: Vec<&TradeResult> = trades
        .iter()
        .filter(|trade| trade.closed_at.is_some() || trade.close_time_unknown)
        .collect();
    closed.sort_by_key(|trade| (trade.closed_at.unwrap_or(trade.opened_at), trade.opened_at));
    if closed.is_empty() {
        return Stats::empty();
    }

    let count = closed.len();
    let wins = closed.iter().filter(|trade| trade.net > 0.0).count();
    let losses = closed.iter().filter(|trade| trade.net < 0.0).count();
    let profit: f64 = closed
        .iter()
        .filter(|trade| trade.net > 0.0)
        .map(|trade| trade.net)
        .sum();
    let loss: f64 = closed
        .iter()
        .filter(|trade| trade.net < 0.0)
        .map(|trade| trade.net)
        .sum();
    let r_values: Vec<f64> = closed.iter().filter_map(|trade| trade.r_multiple).collect();
    let gross: f64 = closed.iter().map(|trade| trade.gross).sum();
    let net: f64 = closed.iter().map(|trade| trade.net).sum();

    let mut total = 0.0;
    let mut peak = 0.0_f64;
    let mut drawdown = 0.0_f64;
    let mut equity = Vec::with_capacity(count);
    for trade in &closed {
        total += trade.net;
        peak = peak.max(total);
        drawdown = drawdown.max(peak - total);
        equity.push(EquityPoint {
            ts: trade.closed_at.unwrap_or(trade.opened_at),
            net: total,
        });
    }

    Stats {
        count,
        wins,
        losses,
        win_rate: wins as f64 / count as f64,
        avg_win: profit / wins.max(1) as f64,
        avg_loss: loss / losses.max(1) as f64,
        avg_r: if r_values.is_empty() {
            0.0
        } else {
            r_values.iter().sum::<f64>() / r_values.len() as f64
        },
        expectancy: net / count as f64,
        profit_factor: (loss < 0.0).then(|| profit / loss.abs()),
        gross,
        net,
        max_drawdown: drawdown,
        best: closed
            .iter()
            .map(|trade| trade.net)
            .fold(None, |best: Option<f64>, net| {
                Some(best.map_or(net, |best| best.max(net)))
            }),
        worst: closed
            .iter()
            .map(|trade| trade.net)
            .fold(None, |worst: Option<f64>, net| {
                Some(worst.map_or(net, |worst| worst.min(net)))
            }),
        costs_unknown: closed.iter().filter(|trade| trade.costs_unknown).count(),
        equity,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trade(closed_at: i64, net: f64, r: Option<f64>) -> TradeResult {
        TradeResult {
            opened_at: closed_at - 60,
            closed_at: Some(closed_at),
            close_time_unknown: false,
            entry_time_unknown: false,
            costs_unknown: false,
            gross: net,
            net,
            r_multiple: r,
        }
    }

    /// 70.17: a trade whose costs the venue never stated is counted, not
    /// silently folded in as a zero.
    #[test]
    fn unknown_costs_are_counted() {
        let mut unknown = trade(20, 5.0, None);
        unknown.costs_unknown = true;
        let stats = summarize(&[trade(10, 1.0, None), unknown]);
        assert_eq!(stats.count, 2);
        assert_eq!(stats.costs_unknown, 1);
        assert_eq!(stats.net, 6.0);
    }

    /// A second, deliberately naive implementation to agree with.
    fn brute_force(trades: &[TradeResult]) -> (usize, usize, f64, f64, f64, f64) {
        let mut closed: Vec<&TradeResult> =
            trades.iter().filter(|t| t.closed_at.is_some()).collect();
        closed.sort_by_key(|t| t.closed_at);
        let count = closed.len();
        if count == 0 {
            return (0, 0, 0.0, 0.0, 0.0, 0.0);
        }
        let mut wins = 0;
        let mut win_sum = 0.0_f64;
        let mut loss_sum = 0.0_f64;
        let mut net = 0.0_f64;
        let mut peak = 0.0_f64;
        let mut dd = 0.0_f64;
        for trade in closed {
            net += trade.net;
            if trade.net > 0.0 {
                wins += 1;
                win_sum += trade.net;
            } else if trade.net < 0.0 {
                loss_sum += trade.net;
            }
            peak = peak.max(net);
            dd = dd.max(peak - net);
        }
        (count, wins, win_sum, loss_sum, net, dd)
    }

    #[test]
    fn the_fixtures_hold_and_the_reference_agrees() {
        #[derive(Deserialize)]
        struct Case {
            name: String,
            note: String,
            trades: Vec<TradeResult>,
            expected: Expected,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Expected {
            count: usize,
            wins: usize,
            losses: usize,
            win_rate: f64,
            avg_win: f64,
            avg_loss: f64,
            avg_r: f64,
            expectancy: f64,
            profit_factor: Option<f64>,
            gross: f64,
            net: f64,
            max_drawdown: f64,
            best: Option<f64>,
            worst: Option<f64>,
        }
        #[derive(Deserialize)]
        struct Fixtures {
            cases: Vec<Case>,
        }

        let fixtures: Fixtures =
            serde_json::from_str(include_str!("../../../fixtures/journal/stats.json"))
                .expect("fixtures");
        assert!(fixtures.cases.len() >= 4);
        for case in &fixtures.cases {
            assert!(!case.note.trim().is_empty(), "{} has no note", case.name);
            let stats = summarize(&case.trades);
            let want = &case.expected;
            assert_eq!(stats.count, want.count, "{}: count", case.name);
            assert_eq!(stats.wins, want.wins, "{}: wins", case.name);
            assert_eq!(stats.losses, want.losses, "{}: losses", case.name);
            let near = |left: f64, right: f64, field: &str| {
                assert!(
                    (left - right).abs() < 1e-6,
                    "{}: {field} is {left}, expected {right}",
                    case.name
                );
            };
            near(stats.win_rate, want.win_rate, "win_rate");
            near(stats.avg_win, want.avg_win, "avg_win");
            near(stats.avg_loss, want.avg_loss, "avg_loss");
            near(stats.avg_r, want.avg_r, "avg_r");
            near(stats.expectancy, want.expectancy, "expectancy");
            match (stats.profit_factor, want.profit_factor) {
                (Some(left), Some(right)) => near(left, right, "profit_factor"),
                (None, None) => {}
                (left, right) => panic!("{}: {left:?} vs {right:?}", case.name),
            }
            near(stats.gross, want.gross, "gross");
            near(stats.net, want.net, "net");
            near(stats.max_drawdown, want.max_drawdown, "max_drawdown");
            assert_eq!(stats.best, want.best, "{}: best", case.name);
            assert_eq!(stats.worst, want.worst, "{}: worst", case.name);
            let (count, wins, win_sum, loss_sum, net, dd) = brute_force(&case.trades);
            assert_eq!((stats.count, stats.wins), (count, wins), "{}", case.name);
            near(
                stats.avg_win,
                win_sum / wins.max(1) as f64,
                "reference avg_win",
            );
            near(
                stats.avg_loss,
                loss_sum / (count - wins).max(1) as f64,
                "reference avg_loss",
            );
            near(stats.net, net, "reference net");
            near(stats.max_drawdown, dd, "reference drawdown");
            assert_eq!(stats.equity.len(), stats.count);
        }
    }

    #[test]
    fn an_empty_set_is_zeros_never_nan() {
        let stats = summarize(&[]);
        assert_eq!(stats, Stats::empty());
        assert!(stats.win_rate.is_finite());
        assert!(stats.expectancy.is_finite());
        assert_eq!(stats.best, None);
    }

    #[test]
    fn open_trades_are_ignored() {
        let mut open = trade(10, 999.0, Some(9.0));
        open.closed_at = None;
        let stats = summarize(&[open, trade(20, 10.0, Some(1.0))]);
        assert_eq!(stats.count, 1);
        assert_eq!(stats.net, 10.0);
    }

    #[test]
    fn the_drawdown_is_peak_to_trough() {
        // +100, -150, -50, +200: the trough is -150 below the 100 peak.
        let stats = summarize(&[
            trade(1, 100.0, None),
            trade(2, -150.0, None),
            trade(3, -50.0, None),
            trade(4, 200.0, None),
        ]);
        assert_eq!(stats.max_drawdown, 200.0);
        assert_eq!(stats.equity[3].net, 100.0);
    }
}
