use crate::domain::accounting::SpotPortfolioLedger;
use crate::domain::error::DomainError;
use crate::domain::types::{
    AssetSymbol, InstrumentRules, Money1e8, Price1e8, Qty1e8, Universe, WalletSnapshot, SCALE_1E8,
};

pub const EXTERNAL_CASH_TOLERANCE_1E8: i128 = 100_000; // 0.001 USDT

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseDiscrepancy {
    pub symbol: AssetSymbol,
    pub ledger_qty_1e8: Qty1e8,
    pub wallet_qty_1e8: Qty1e8,
    pub diff_1e8: i128,
    pub base_precision_1e8: Qty1e8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileReport {
    pub external_cash_delta_1e8: Money1e8,
    pub base_discrepancies: Vec<BaseDiscrepancy>,
    pub dust_notices: Vec<BaseDiscrepancy>,
}

fn check_len(field: &'static str, expected: usize, actual: usize) -> Result<(), DomainError> {
    if actual != expected {
        return Err(DomainError::CorruptStateLength {
            field,
            expected,
            actual,
        });
    }
    Ok(())
}

pub fn reconcile_live_wallet(
    universe: &Universe,
    ledger: &mut SpotPortfolioLedger,
    wallet: &WalletSnapshot,
    rules: &[InstrumentRules],
    prices: &[Price1e8],
    had_recent_orders: bool,
) -> Result<ReconcileReport, DomainError> {
    let n = universe.len();
    check_len("ledger.num_assets", n, ledger.num_assets())?;
    check_len("wallet.coin_free_1e8", n, wallet.coin_free_1e8.len())?;
    check_len("wallet.coin_locked_1e8", n, wallet.coin_locked_1e8.len())?;
    check_len("rules", n, rules.len())?;
    check_len("prices_1e8", n, prices.len())?;

    for (id, sym) in universe.iter_with_ids() {
        let i = id.index();
        if rules[i].symbol != *sym {
            return Err(DomainError::InvalidInstrumentRules(format!(
                "reconcile rules[{i}] symbol '{}' does not match universe symbol '{sym}'",
                rules[i].symbol
            )));
        }
        if rules[i].base_precision.raw() <= 0 {
            return Err(DomainError::InvalidInstrumentRules(format!(
                "reconcile rules[{i}] symbol '{sym}' base_precision must be positive"
            )));
        }
        if rules[i].min_order_amt.raw() <= 0 {
            return Err(DomainError::InvalidInstrumentRules(format!(
                "reconcile rules[{i}] symbol '{sym}' min_order_amt must be positive"
            )));
        }
        if prices[i].raw() <= 0 {
            return Err(DomainError::InvalidParameter(
                "reconcile price must be positive",
            ));
        }
    }

    let wallet_usdt = wallet.usdt_free_1e8.checked_add(wallet.usdt_locked_1e8)?;
    let delta = wallet_usdt
        .raw()
        .checked_sub(ledger.cash_1e8().raw())
        .ok_or(DomainError::ArithmeticOverflow)?;
    let delta_abs = delta.checked_abs().ok_or(DomainError::ArithmeticOverflow)?;

    let mut external_cash_delta_1e8 = Money1e8::ZERO;
    if !had_recent_orders && delta_abs > EXTERNAL_CASH_TOLERANCE_1E8 {
        if delta > 0 {
            let dep = Money1e8(delta);
            let _ = ledger.record_external_deposit(dep, prices)?;
            external_cash_delta_1e8 = dep;
        } else {
            let wdr_abs = delta.checked_neg().ok_or(DomainError::ArithmeticOverflow)?;
            let _ = ledger.record_external_withdrawal(Money1e8(wdr_abs), prices)?;
            external_cash_delta_1e8 = Money1e8(delta);
        }
    }

    let mut base_discrepancies = Vec::new();
    let mut dust_notices = Vec::new();
    for (id, sym) in universe.iter_with_ids() {
        let i = id.index();
        let wallet_coin = wallet.coin_free_1e8[i].checked_add(wallet.coin_locked_1e8[i])?;
        let ledger_qty = ledger.position(id)?.qty_1e8;
        let diff_1e8 = wallet_coin
            .raw()
            .checked_sub(ledger_qty.raw())
            .ok_or(DomainError::ArithmeticOverflow)?;

        if diff_1e8 < 0 {
            let shortfall_1e8 = diff_1e8
                .checked_neg()
                .ok_or(DomainError::ArithmeticOverflow)?;
            if shortfall_1e8 > rules[i].base_precision.raw() {
                base_discrepancies.push(BaseDiscrepancy {
                    symbol: sym.clone(),
                    ledger_qty_1e8: ledger_qty,
                    wallet_qty_1e8: wallet_coin,
                    diff_1e8,
                    base_precision_1e8: rules[i].base_precision,
                });
            }
        } else if diff_1e8 > rules[i].base_precision.raw() {
            let prod = diff_1e8
                .checked_mul(prices[i].raw())
                .ok_or(DomainError::ArithmeticOverflow)?;
            let excess_notional_1e8 = prod
                .checked_add(SCALE_1E8 - 1)
                .ok_or(DomainError::ArithmeticOverflow)?
                / SCALE_1E8;
            let disc = BaseDiscrepancy {
                symbol: sym.clone(),
                ledger_qty_1e8: ledger_qty,
                wallet_qty_1e8: wallet_coin,
                diff_1e8,
                base_precision_1e8: rules[i].base_precision,
            };
            if Money1e8(excess_notional_1e8) >= rules[i].min_order_amt {
                base_discrepancies.push(disc);
            } else {
                dust_notices.push(disc);
            }
        }
    }

    Ok(ReconcileReport {
        external_cash_delta_1e8,
        base_discrepancies,
        dust_notices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_rules(universe: &Universe) -> Vec<InstrumentRules> {
        universe
            .symbols()
            .iter()
            .map(|sym| InstrumentRules {
                symbol: sym.clone(),
                base_precision: Qty1e8(100_000), // 0.001
                quote_precision: Money1e8(1_000_000),
                min_order_qty: Qty1e8(100_000),
                min_order_amt: Money1e8(500_000_000),
                tick_size: Price1e8(1_000_000),
                is_trading: true,
            })
            .collect()
    }

    #[test]
    fn reconcile_detects_deposit_and_base_mismatch() -> Result<(), DomainError> {
        let universe = Universe::default_universe()?;
        let n = universe.len();
        let mut ledger = SpotPortfolioLedger::new(Money1e8(100_000_000_000), n)?;
        let rules = mk_rules(&universe);
        let prices = vec![Price1e8(10_000_000_000); n];

        let mut coin_free = vec![Qty1e8::ZERO; n];
        coin_free[0] = Qty1e8(6_000_000); // BTC mismatch ($6.00 >= $5.00 min_order_amt)
        coin_free[5] = Qty1e8(5_000_000); // XAUT mismatch ($5.00 >= $5.00 min_order_amt)

        let wallet = WalletSnapshot {
            usdt_free_1e8: Money1e8(125_000_000_000), // +250 USDT external deposit
            usdt_locked_1e8: Money1e8::ZERO,
            coin_free_1e8: coin_free,
            coin_locked_1e8: vec![Qty1e8::ZERO; n],
            fetched_at_ms: 1_700_000_000_000,
        };

        let report =
            reconcile_live_wallet(&universe, &mut ledger, &wallet, &rules, &prices, false)?;
        assert_eq!(report.external_cash_delta_1e8, Money1e8(25_000_000_000));
        assert_eq!(ledger.cash_1e8(), Money1e8(125_000_000_000));
        assert_eq!(report.base_discrepancies.len(), 2);
        assert_eq!(report.base_discrepancies[0].symbol.as_str(), "BTCUSDT");
        assert_eq!(report.base_discrepancies[1].symbol.as_str(), "XAUTUSDT");
        assert!(report.dust_notices.is_empty());
        Ok(())
    }

    #[test]
    fn reconcile_allows_sub_min_order_amt_xaut_dust_excess_with_notice_and_zero_drift(
    ) -> Result<(), DomainError> {
        let universe = Universe::default_universe()?;
        let n = universe.len();
        let xaut_id = universe
            .symbol_id_by_str("XAUTUSDT")
            .ok_or_else(|| DomainError::UnknownSymbol("XAUTUSDT".to_string()))?;
        let xaut_idx = xaut_id.index();

        let mut ledger = SpotPortfolioLedger::new(Money1e8(100_000_000_000), n)?;
        let mut rules = mk_rules(&universe);
        rules[xaut_idx].base_precision = Qty1e8(1_000); // 0.00001 XAUT
        rules[xaut_idx].min_order_qty = Qty1e8(1_000);
        rules[xaut_idx].min_order_amt = Money1e8(500_000_000); // $5.00

        let mut prices = vec![Price1e8(10_000_000_000); n];
        prices[xaut_idx] = Price1e8(360_000_000_000); // $3,600.00

        // 3 consecutive XAUTUSDT buys whose real wallet credits include fractional remainders
        // (+433, +433, +434 => +1_300 = 0.000013 XAUT > base_precision = 1_000)
        // while apply_buy_fill floors ledger qty to base_precision = 1_000.
        let buys: [(i128, i128, i128); 3] = [
            (10_000_000_000, 2_778_211, 2_778), // net 2_775_433 -> ledger 2_775_000 (+433)
            (10_000_000_000, 2_778_211, 2_778), // net 2_775_433 -> ledger 2_775_000 (+433)
            (10_000_000_000, 2_778_212, 2_778), // net 2_775_434 -> ledger 2_775_000 (+434)
        ];
        let mut wallet_xaut_1e8 = 0i128;
        for (quote_spent, gross_base, fee_base) in buys {
            ledger.apply_buy_fill(
                xaut_id,
                Money1e8(quote_spent),
                Qty1e8(gross_base),
                Qty1e8(fee_base),
                rules[xaut_idx].base_precision,
            )?;
            wallet_xaut_1e8 = wallet_xaut_1e8
                .checked_add(gross_base - fee_base)
                .ok_or(DomainError::ArithmeticOverflow)?;
        }

        let ledger_xaut_1e8 = ledger.position(xaut_id)?.qty_1e8.raw();
        let diff_1e8 = wallet_xaut_1e8 - ledger_xaut_1e8;
        assert_eq!(ledger_xaut_1e8, 8_325_000);
        assert_eq!(wallet_xaut_1e8, 8_326_300);
        assert_eq!(diff_1e8, 1_300);
        assert!(diff_1e8 > rules[xaut_idx].base_precision.raw());

        let prod = diff_1e8
            .checked_mul(prices[xaut_idx].raw())
            .ok_or(DomainError::ArithmeticOverflow)?;
        let excess_notional_ceil_1e8 = prod
            .checked_add(SCALE_1E8 - 1)
            .ok_or(DomainError::ArithmeticOverflow)?
            / SCALE_1E8;
        assert_eq!(excess_notional_ceil_1e8, 4_680_000); // $0.0468 < $5.00
        assert!(Money1e8(excess_notional_ceil_1e8) < rules[xaut_idx].min_order_amt);

        let mut coin_free = vec![Qty1e8::ZERO; n];
        coin_free[xaut_idx] = Qty1e8(wallet_xaut_1e8);
        let wallet = WalletSnapshot {
            usdt_free_1e8: ledger.cash_1e8(),
            usdt_locked_1e8: Money1e8::ZERO,
            coin_free_1e8: coin_free,
            coin_locked_1e8: vec![Qty1e8::ZERO; n],
            fetched_at_ms: 1_700_000_000_000,
        };

        let report =
            reconcile_live_wallet(&universe, &mut ledger, &wallet, &rules, &prices, false)?;
        assert_eq!(report.external_cash_delta_1e8, Money1e8::ZERO);
        assert!(report.base_discrepancies.is_empty());
        assert_eq!(report.dust_notices.len(), 1);
        assert_eq!(report.dust_notices[0].symbol.as_str(), "XAUTUSDT");
        assert_eq!(report.dust_notices[0].diff_1e8, 1_300);
        assert_eq!(report.dust_notices[0].ledger_qty_1e8, Qty1e8(8_325_000));
        assert_eq!(report.dust_notices[0].wallet_qty_1e8, Qty1e8(8_326_300));
        assert_eq!(report.dust_notices[0].base_precision_1e8, Qty1e8(1_000));
        assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);
        Ok(())
    }

    #[test]
    fn reconcile_rejects_tradable_excess_and_any_shortfall_asymmetrically(
    ) -> Result<(), DomainError> {
        let universe = Universe::default_universe()?;
        let n = universe.len();
        let xaut_id = universe
            .symbol_id_by_str("XAUTUSDT")
            .ok_or_else(|| DomainError::UnknownSymbol("XAUTUSDT".to_string()))?;
        let xaut_idx = xaut_id.index();

        let mut rules = mk_rules(&universe);
        rules[xaut_idx].base_precision = Qty1e8(1_000); // 0.00001 XAUT
        rules[xaut_idx].min_order_qty = Qty1e8(1_000);
        rules[xaut_idx].min_order_amt = Money1e8(500_000_000); // $5.00

        // Case A: tradable excess (wallet - ledger = +0.002 XAUT @ $3,680 = $7.36 >= $5.00)
        let mut ledger_a = SpotPortfolioLedger::new(Money1e8(100_000_000_000), n)?;
        let mut prices_a = vec![Price1e8(10_000_000_000); n];
        prices_a[xaut_idx] = Price1e8(368_000_000_000); // $3,680.00
        let mut coin_free_a = vec![Qty1e8::ZERO; n];
        coin_free_a[xaut_idx] = Qty1e8(200_000); // +0.002 XAUT
        let wallet_a = WalletSnapshot {
            usdt_free_1e8: ledger_a.cash_1e8(),
            usdt_locked_1e8: Money1e8::ZERO,
            coin_free_1e8: coin_free_a,
            coin_locked_1e8: vec![Qty1e8::ZERO; n],
            fetched_at_ms: 1_700_000_000_000,
        };
        let report_a = reconcile_live_wallet(
            &universe,
            &mut ledger_a,
            &wallet_a,
            &rules,
            &prices_a,
            false,
        )?;
        assert_eq!(report_a.base_discrepancies.len(), 1);
        assert_eq!(report_a.base_discrepancies[0].symbol.as_str(), "XAUTUSDT");
        assert_eq!(report_a.base_discrepancies[0].diff_1e8, 200_000);
        assert!(report_a.dust_notices.is_empty());

        // Case B: exact ceil boundary proving ceil vs floor:
        // diff = 1.5 (150_000_000) @ price $3.33333333 (333_333_333)
        // prod = 49_999_999_950_000_000 => floor = $4.99999999 (< $5), ceil = $5.00000000 (>= $5)
        let mut ledger_b = SpotPortfolioLedger::new(Money1e8(100_000_000_000), n)?;
        let mut prices_b = vec![Price1e8(10_000_000_000); n];
        prices_b[xaut_idx] = Price1e8(333_333_333);
        let diff_b = 150_000_000i128;
        let prod_b = diff_b
            .checked_mul(prices_b[xaut_idx].raw())
            .ok_or(DomainError::ArithmeticOverflow)?;
        assert_eq!(prod_b / SCALE_1E8, 499_999_999);
        assert_eq!(
            prod_b
                .checked_add(SCALE_1E8 - 1)
                .ok_or(DomainError::ArithmeticOverflow)?
                / SCALE_1E8,
            500_000_000
        );
        let mut coin_free_b = vec![Qty1e8::ZERO; n];
        coin_free_b[xaut_idx] = Qty1e8(diff_b);
        let wallet_b = WalletSnapshot {
            usdt_free_1e8: ledger_b.cash_1e8(),
            usdt_locked_1e8: Money1e8::ZERO,
            coin_free_1e8: coin_free_b,
            coin_locked_1e8: vec![Qty1e8::ZERO; n],
            fetched_at_ms: 1_700_000_000_000,
        };
        let report_b = reconcile_live_wallet(
            &universe,
            &mut ledger_b,
            &wallet_b,
            &rules,
            &prices_b,
            false,
        )?;
        assert_eq!(report_b.base_discrepancies.len(), 1);
        assert_eq!(report_b.base_discrepancies[0].symbol.as_str(), "XAUTUSDT");
        assert_eq!(report_b.base_discrepancies[0].diff_1e8, diff_b);
        assert!(report_b.dust_notices.is_empty());

        // Case C: strict shortfall asymmetry (wallet - ledger = -0.00002 XAUT @ $3,600 = -$0.072,
        // far below $5.00 min_order_amt, yet |-2_000| > base_precision = 1_000 -> MUST flag mismatch)
        let mut ledger_c = SpotPortfolioLedger::new(Money1e8(100_000_000_000), n)?;
        let mut prices_c = vec![Price1e8(10_000_000_000); n];
        prices_c[xaut_idx] = Price1e8(360_000_000_000); // $3,600.00
        ledger_c.apply_buy_fill(
            xaut_id,
            Money1e8(360_000_000),
            Qty1e8(100_100),
            Qty1e8(100),
            rules[xaut_idx].base_precision,
        )?;
        assert_eq!(ledger_c.position(xaut_id)?.qty_1e8, Qty1e8(100_000));

        let mut coin_free_c = vec![Qty1e8::ZERO; n];
        coin_free_c[xaut_idx] = Qty1e8(98_000); // shortfall of -2_000 (-0.00002 XAUT)
        let wallet_c = WalletSnapshot {
            usdt_free_1e8: ledger_c.cash_1e8(),
            usdt_locked_1e8: Money1e8::ZERO,
            coin_free_1e8: coin_free_c,
            coin_locked_1e8: vec![Qty1e8::ZERO; n],
            fetched_at_ms: 1_700_000_000_000,
        };
        let report_c = reconcile_live_wallet(
            &universe,
            &mut ledger_c,
            &wallet_c,
            &rules,
            &prices_c,
            false,
        )?;
        assert_eq!(report_c.base_discrepancies.len(), 1);
        assert_eq!(report_c.base_discrepancies[0].symbol.as_str(), "XAUTUSDT");
        assert_eq!(report_c.base_discrepancies[0].diff_1e8, -2_000);
        assert!(report_c.dust_notices.is_empty());
        Ok(())
    }

    #[test]
    fn reconcile_validates_rules_and_prices_before_mutating_ledger() -> Result<(), DomainError> {
        let universe = Universe::default_universe()?;
        let n = universe.len();
        let initial_cash = Money1e8(100_000_000_000);
        let wallet = WalletSnapshot {
            usdt_free_1e8: Money1e8(125_000_000_000), // +250 USDT external deposit
            usdt_locked_1e8: Money1e8::ZERO,
            coin_free_1e8: vec![Qty1e8::ZERO; n],
            coin_locked_1e8: vec![Qty1e8::ZERO; n],
            fetched_at_ms: 1_700_000_000_000,
        };

        // 1) Invalid price (0) must fail BEFORE mutating ledger cash/deposits
        let mut ledger_bad_price = SpotPortfolioLedger::new(initial_cash, n)?;
        let rules_ok = mk_rules(&universe);
        let mut bad_prices = vec![Price1e8(10_000_000_000); n];
        bad_prices[0] = Price1e8::ZERO;
        let res_price = reconcile_live_wallet(
            &universe,
            &mut ledger_bad_price,
            &wallet,
            &rules_ok,
            &bad_prices,
            false,
        );
        assert!(matches!(res_price, Err(DomainError::InvalidParameter(_))));
        assert_eq!(ledger_bad_price.cash_1e8(), initial_cash);
        assert_eq!(ledger_bad_price.total_deposits_1e8(), initial_cash);

        // 2) Invalid rule (min_order_amt = 0) must fail BEFORE mutating ledger cash/deposits
        let mut ledger_bad_rule = SpotPortfolioLedger::new(initial_cash, n)?;
        let mut bad_rules = mk_rules(&universe);
        bad_rules[0].min_order_amt = Money1e8::ZERO;
        let prices_ok = vec![Price1e8(10_000_000_000); n];
        let res_rule = reconcile_live_wallet(
            &universe,
            &mut ledger_bad_rule,
            &wallet,
            &bad_rules,
            &prices_ok,
            false,
        );
        assert!(matches!(
            res_rule,
            Err(DomainError::InvalidInstrumentRules(_))
        ));
        assert_eq!(ledger_bad_rule.cash_1e8(), initial_cash);
        assert_eq!(ledger_bad_rule.total_deposits_1e8(), initial_cash);
        Ok(())
    }
}
