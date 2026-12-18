//! An agent's trading mode and its caps (docs/ROADMAP.md → 51.6, moved here
//! by 67.3).
//!
//! Off by default: a token/account pair has no row, or `mode = 'none'`. The
//! mode decides what an agent may do — `propose` only writes a draft,
//! `confirm` lets a human execute it, `auto` executes at once — and the caps
//! apply on top of every mode. A `trade` scope is necessary too; neither one
//! grants the other.
//!
//! Nothing here reads a row or a clock: the caller loads the policy, checks
//! the kill switch and the account, and turns one of these refusals into its
//! own API error.

/// The modes a row can hold; `none` means "this agent never trades here".
pub const MODES: [&str; 4] = ["none", "propose", "confirm", "auto"];
/// A draft nobody confirms in this window expires.
pub const DRAFT_SECONDS: i64 = 15 * 60;

#[derive(Default)]
pub struct Policy {
    pub mode: String,
    pub max_lots_per_order: Option<f64>,
    pub max_open_lots: Option<f64>,
    pub symbols: Vec<String>,
    pub max_loss_per_day: Option<f64>,
    pub max_orders_per_hour: Option<i64>,
    /// 51.9 — the owner let this agent run money commands through the tab.
    pub ui_money: bool,
}

impl Policy {
    pub fn mode(&self) -> &str {
        if self.mode.is_empty() {
            "none"
        } else {
            &self.mode
        }
    }

    /// The mode check for one action. `needed` is the lowest mode that allows
    /// it: `auto` also allows `confirm` and `propose`.
    pub fn allows(&self, needed: &str) -> bool {
        match self.mode() {
            "auto" => true,
            "confirm" => needed != "auto",
            "propose" => needed == "propose",
            _ => false,
        }
    }

    /// Why the symbol list refuses `symbol`, or `None`. The caller uppercases
    /// it first; an empty symbol (a browser money command) never matches.
    pub fn symbol_breach(&self, symbol: &str) -> Option<String> {
        let symbol = crate::costs::canonical_symbol(symbol);
        (!symbol.is_empty()
            && !self.symbols.is_empty()
            && !self
                .symbols
                .iter()
                .any(|held| crate::costs::canonical_symbol(held) == symbol))
        .then(|| format!("the agent's list does not allow {symbol}"))
    }

    /// Why the per-order lot cap refuses `lots`, or `None`.
    pub fn lots_breach(&self, lots: f64) -> Option<String> {
        self.max_lots_per_order
            .filter(|cap| lots > *cap)
            .map(|cap| format!("the agent's cap is {cap} lots per order"))
    }

    /// Why the open-lot cap refuses `open + lots`, or `None`. 0.1 + 0.1 is
    /// 0.20000000000000001 in binary; a lot is a real number.
    pub fn open_lots_breach(&self, open: f64, lots: f64) -> Option<String> {
        self.max_open_lots
            .filter(|cap| open + lots > cap + 1e-9)
            .map(|cap| format!("the agent's cap is {cap} lots open (currently {open})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(mode: &str) -> Policy {
        Policy {
            mode: mode.to_owned(),
            ..Policy::default()
        }
    }

    /// 51.6: `auto` allows every action, `confirm` everything but `auto`, and
    /// `propose` only a proposal.
    #[test]
    fn the_mode_ladder_allows_only_what_it_should() {
        let auto = policy("auto");
        assert!(auto.allows("auto") && auto.allows("confirm") && auto.allows("propose"));
        let confirm = policy("confirm");
        assert!(!confirm.allows("auto") && confirm.allows("confirm") && confirm.allows("propose"));
        let propose = policy("propose");
        assert!(!propose.allows("auto") && !propose.allows("confirm") && propose.allows("propose"));
        assert!(!policy("none").allows("propose"));
        assert!(!Policy::default().allows("propose"));
    }

    /// 51.6: the caps refuse one step over and pass the boundary; an empty
    /// symbol list means any symbol, an empty symbol means "no list check".
    #[test]
    fn the_caps_pass_the_boundary_and_refuse_one_step_more() {
        let mut policy = Policy {
            max_lots_per_order: Some(1.0),
            max_open_lots: Some(2.0),
            symbols: vec!["EURUSD".to_owned()],
            ..Policy::default()
        };
        assert!(policy.lots_breach(1.0).is_none());
        assert!(policy.lots_breach(1.0001).is_some());
        assert!(policy.open_lots_breach(1.7, 0.3).is_none());
        assert!(policy.open_lots_breach(1.7, 0.3001).is_some());
        assert!(policy.symbol_breach("EURUSD").is_none());
        assert!(policy.symbol_breach("GBPUSD").is_some());
        assert!(policy.symbol_breach("").is_none());
        policy.symbols.clear();
        assert!(policy.symbol_breach("GBPUSD").is_none());
    }
}
