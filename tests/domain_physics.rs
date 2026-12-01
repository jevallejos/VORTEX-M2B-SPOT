use vortex_m2b_spot::domain::accounting::{SpotPortfolioLedger, DEFAULT_SPOT_FEE_RATE};
use vortex_m2b_spot::domain::error::DomainError;
use vortex_m2b_spot::domain::indicators::{
    garman_klass_ewma_vol, tsmom_multi_horizon, tsmom_multi_horizon_at, A0_4H_BARS_PER_DAY,
    B2_01_BARS_PER_DAY, B2_01_LOOKBACKS, B2_01_N_EFF, SIGMA_BAR_FLOOR,
};
use vortex_m2b_spot::domain::strategy::{
    aggregate_1h_to_4h, compute_b2_01_signals, compute_vol_targeted_weights,
    filter_strictly_closed_1h, is_4h_utc_close, plan_rebalance_orders, RebalancePlanInput, L_MAX,
    MIN_CLOSED_1H_CANDLES, SIGMA_TARGET, VOL_FLOOR_ANN, W_MAX,
};
use vortex_m2b_spot::domain::types::{
    make_order_link_id, mul_div_floor_nonneg, mul_div_round, parse_decimal_1e8, AssetSymbol,
    Candle, DomainEvent, InstrumentRules, Money1e8, OrderSide, PortfolioSnapshot, PositionState,
    Price1e8, Qty1e8, Rate1e10, SymbolId, Universe, FOUR_HOURS_MS, MAX_UNIVERSE_ASSETS,
    ONE_HOUR_MS, SCALE_1E8,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn mk_candle(
    open_ts_ms: i64,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    volume: f64,
    turnover: f64,
) -> Candle {
    Candle {
        open_ts_ms,
        open,
        high,
        low,
        close,
        volume,
        turnover,
    }
}

fn mk_rule(symbol: &AssetSymbol, base_step: i128, min_qty: i128, min_amt: i128) -> InstrumentRules {
    InstrumentRules {
        symbol: symbol.clone(),
        base_precision: Qty1e8(base_step),
        quote_precision: Money1e8(1_000_000),
        min_order_qty: Qty1e8(min_qty),
        min_order_amt: Money1e8(min_amt),
        tick_size: Price1e8(1_000_000),
        is_trading: true,
    }
}

fn default_rules(universe: &Universe) -> Vec<InstrumentRules> {
    universe
        .symbols()
        .iter()
        .map(|sym| mk_rule(sym, 1_000_000, 1_000_000, 500_000_000))
        .collect()
}

fn build_synthetic_1h_series(len: usize, seed_offset: f64) -> Vec<Candle> {
    let mut out = Vec::with_capacity(len);
    let base_ts = 1_728_000_000_000i64; // Exact UTC midnight (divisible by 4h and 1h)
    for k in 0..len {
        let kf = k as f64;
        let open =
            100.0 + 0.04 * kf + 3.5 * (kf * 0.09 + seed_offset).sin() + 1.2 * (kf * 0.021).cos();
        let close = open * (1.0 + 0.0025 * (kf * 0.17 + seed_offset).cos());
        let high = open.max(close) * (1.0 + 0.006 + 0.002 * (kf * 0.31).sin().abs());
        let low = open.min(close) * (1.0 - 0.005 - 0.002 * (kf * 0.27).cos().abs());
        let vol = 15.0 + (kf % 7.0);
        out.push(mk_candle(
            base_ts + (k as i64) * ONE_HOUR_MS,
            open,
            high,
            low,
            close,
            vol,
            vol * close,
        ));
    }
    out
}

#[test]
fn garman_klass_ewma_closed_form_floor_nan_and_annualization() -> TestResult {
    // 1) Normal + flat bars closed-form check
    let bars = vec![
        mk_candle(0, 100.0, 100.0, 100.0, 100.0, 1.0, 100.0), // flat bar -> variance 0, floor 1e-4
        mk_candle(ONE_HOUR_MS, 100.0, 104.0, 98.0, 102.0, 2.0, 204.0),
        mk_candle(2 * ONE_HOUR_MS, 102.0, 105.0, 101.0, 103.5, 3.0, 310.5),
        mk_candle(3 * ONE_HOUR_MS, 103.5, 103.5, 103.5, 103.5, 0.5, 51.75),
        mk_candle(4 * ONE_HOUR_MS, 103.5, 107.0, 99.5, 100.5, 4.0, 402.0),
    ];

    let n_eff = 10usize;
    let vols_1h = garman_klass_ewma_vol(&bars, n_eff, B2_01_BARS_PER_DAY)?;
    let vols_4h = garman_klass_ewma_vol(&bars, n_eff, A0_4H_BARS_PER_DAY)?;
    assert_eq!(vols_1h.len(), bars.len());
    assert_eq!(vols_4h.len(), bars.len());

    // Independent closed-form computation
    let c_gk = 2.0 * std::f64::consts::LN_2 - 1.0;
    let alpha = 2.0 / ((n_eff as f64) + 1.0);
    let sqrt_8760 = 8760.0f64.sqrt();
    let sqrt_2190 = 2190.0f64.sqrt();

    let mut ewma = 0.0f64;
    for (i, b) in bars.iter().enumerate() {
        let hl = (b.high / b.low).ln();
        let co = (b.close / b.open).ln();
        let v_t = (0.5 * hl * hl - c_gk * co * co).max(0.0);
        ewma = if i == 0 {
            v_t
        } else {
            alpha * v_t + (1.0 - alpha) * ewma
        };
        let exp_sigma_bar = ewma.max(0.0).sqrt().max(1e-4);
        let exp_ann_1h = exp_sigma_bar * sqrt_8760;
        let exp_ann_4h = exp_sigma_bar * sqrt_2190;

        assert!(
            (vols_1h[i].sigma_bar - exp_sigma_bar).abs() < 1e-14,
            "sigma_bar mismatch at {i}"
        );
        assert!(
            (vols_1h[i].sigma_ann - exp_ann_1h).abs() < 1e-12,
            "sigma_ann 1h mismatch at {i}"
        );
        assert!(
            (vols_4h[i].sigma_ann - exp_ann_4h).abs() < 1e-12,
            "sigma_ann 4h mismatch at {i}"
        );
        assert!(
            ((vols_1h[i].sigma_ann / vols_4h[i].sigma_ann) - 2.0).abs() < 1e-13,
            "sqrt(8760)/sqrt(2190) ratio must be 2.0"
        );
    }

    // Flat bar 0 must hit exact floor 1e-4
    assert!((vols_1h[0].sigma_bar - SIGMA_BAR_FLOOR).abs() < 1e-15);

    // 2) NaN / Inf / invalid OHLC rejections
    let bad_candles = [
        mk_candle(0, f64::NAN, 101.0, 99.0, 100.0, 1.0, 100.0),
        mk_candle(0, 100.0, f64::INFINITY, 99.0, 100.0, 1.0, 100.0),
        mk_candle(0, 100.0, 101.0, f64::NEG_INFINITY, 100.0, 1.0, 100.0),
        mk_candle(0, 100.0, 101.0, 99.0, f64::NAN, 1.0, 100.0),
        mk_candle(0, 100.0, 101.0, 99.0, 100.0, f64::NAN, 100.0),
        mk_candle(0, 100.0, 101.0, 99.0, 100.0, 1.0, f64::INFINITY),
        mk_candle(0, 100.0, 99.0, 101.0, 100.0, 1.0, 100.0),
    ];
    for bad in bad_candles {
        let res = garman_klass_ewma_vol(&[bad], n_eff, B2_01_BARS_PER_DAY);
        assert!(matches!(res, Err(DomainError::InvalidCandle(_))));
    }

    Ok(())
}

#[test]
fn tsmom_1h_72_168_504_closed_form_and_1h_to_4h_aggregator() -> TestResult {
    let series = build_synthetic_1h_series(540, 0.3);
    let vols = garman_klass_ewma_vol(&series, B2_01_N_EFF, B2_01_BARS_PER_DAY)?;
    let closes: Vec<f64> = series.iter().map(|c| c.close).collect();
    let sigma_bars: Vec<f64> = vols.iter().map(|v| v.sigma_bar).collect();

    let phi = (1.0 + 5.0f64.sqrt()) * 0.5;
    let weights_and_k = [(72usize, 0.25f64), (168usize, 0.35f64), (504usize, 0.40f64)];

    let full_series = tsmom_multi_horizon(&closes, &sigma_bars, &B2_01_LOOKBACKS)?;
    assert_eq!(full_series.len(), closes.len());
    for (idx, val) in full_series.iter().enumerate().take(504) {
        assert!(
            val.is_none(),
            "expected None before index 504, got at {idx}"
        );
    }

    for &idx in &[504usize, 520usize, 539usize] {
        let mut expected = 0.0f64;
        for &(k, w) in &weights_and_k {
            let z_k = (closes[idx] / closes[idx - k]).ln() / (sigma_bars[idx] * (k as f64).sqrt());
            expected += w * (z_k / phi).tanh();
        }
        let got_at = tsmom_multi_horizon_at(&closes, &sigma_bars, &B2_01_LOOKBACKS, idx)?;
        let got_vec = full_series[idx].ok_or("expected Some tsmom value")?;
        assert!((got_at - expected).abs() < 1e-13);
        assert_eq!(got_at.to_bits(), got_vec.to_bits());
    }

    // 1h -> 4h aggregator exact OHLCVT and incomplete <4-bar bucket discarding
    let t0 = 1_728_000_000_000i64; // 00:00 UTC
    let raw_1h = vec![
        // Incomplete bucket [00:00..04:00): missing 00:00 -> must discard
        mk_candle(t0 + ONE_HOUR_MS, 99.0, 101.0, 98.0, 100.0, 1.0, 100.0),
        mk_candle(t0 + 2 * ONE_HOUR_MS, 100.0, 102.0, 99.0, 101.0, 1.0, 101.0),
        mk_candle(t0 + 3 * ONE_HOUR_MS, 101.0, 103.0, 100.0, 102.0, 1.0, 102.0),
        // Complete bucket [04:00..08:00)
        mk_candle(t0 + 4 * ONE_HOUR_MS, 110.0, 114.0, 109.0, 112.0, 2.0, 224.0),
        mk_candle(t0 + 5 * ONE_HOUR_MS, 112.0, 119.5, 111.0, 115.0, 3.5, 402.5),
        mk_candle(
            t0 + 6 * ONE_HOUR_MS,
            115.0,
            116.0,
            106.25,
            108.0,
            4.0,
            432.0,
        ),
        mk_candle(
            t0 + 7 * ONE_HOUR_MS,
            108.0,
            113.0,
            107.0,
            111.75,
            1.5,
            167.625,
        ),
        // Incomplete bucket [08:00..12:00): only 3 bars (missing 10:00) -> must discard
        mk_candle(
            t0 + 8 * ONE_HOUR_MS,
            111.75,
            115.0,
            110.0,
            113.0,
            2.0,
            226.0,
        ),
        mk_candle(t0 + 9 * ONE_HOUR_MS, 113.0, 114.0, 112.0, 112.5, 1.0, 112.5),
        mk_candle(
            t0 + 11 * ONE_HOUR_MS,
            112.5,
            116.0,
            112.0,
            115.0,
            2.0,
            230.0,
        ),
        // Complete bucket [12:00..16:00)
        mk_candle(
            t0 + 12 * ONE_HOUR_MS,
            120.0,
            125.0,
            118.0,
            124.0,
            5.0,
            620.0,
        ),
        mk_candle(
            t0 + 13 * ONE_HOUR_MS,
            124.0,
            128.0,
            122.0,
            123.0,
            6.0,
            738.0,
        ),
        mk_candle(
            t0 + 14 * ONE_HOUR_MS,
            123.0,
            126.0,
            117.0,
            119.0,
            4.0,
            476.0,
        ),
        mk_candle(
            t0 + 15 * ONE_HOUR_MS,
            119.0,
            122.0,
            118.5,
            121.5,
            3.0,
            364.5,
        ),
        // Trailing incomplete bucket [16:00..20:00): 2 bars -> must discard
        mk_candle(
            t0 + 16 * ONE_HOUR_MS,
            121.5,
            123.0,
            120.0,
            122.0,
            1.0,
            122.0,
        ),
        mk_candle(
            t0 + 17 * ONE_HOUR_MS,
            122.0,
            124.0,
            121.0,
            123.0,
            1.0,
            123.0,
        ),
    ];

    let bars_4h = aggregate_1h_to_4h(&raw_1h)?;
    assert_eq!(bars_4h.len(), 2);

    assert_eq!(bars_4h[0].open_ts_ms, t0 + FOUR_HOURS_MS);
    assert_eq!(bars_4h[0].open, 110.0);
    assert_eq!(bars_4h[0].high, 119.5);
    assert_eq!(bars_4h[0].low, 106.25);
    assert_eq!(bars_4h[0].close, 111.75);
    assert!((bars_4h[0].volume - 11.0).abs() < 1e-12);
    assert!((bars_4h[0].turnover - 1226.125).abs() < 1e-12);

    assert_eq!(bars_4h[1].open_ts_ms, t0 + 3 * FOUR_HOURS_MS);
    assert_eq!(bars_4h[1].open, 120.0);
    assert_eq!(bars_4h[1].high, 128.0);
    assert_eq!(bars_4h[1].low, 117.0);
    assert_eq!(bars_4h[1].close, 121.5);
    assert!((bars_4h[1].volume - 18.0).abs() < 1e-12);
    assert!((bars_4h[1].turnover - 2198.5).abs() < 1e-12);

    // Boundary predicate check
    assert!(is_4h_utc_close(t0 + 3 * ONE_HOUR_MS));
    assert!(is_4h_utc_close(t0 + 7 * ONE_HOUR_MS));
    assert!(!is_4h_utc_close(t0 + 2 * ONE_HOUR_MS));
    assert!(!is_4h_utc_close(t0 + 4 * ONE_HOUR_MS));

    Ok(())
}

#[test]
fn zero_lookahead_b2_01_bit_identical_after_future_perturbation() -> TestResult {
    let cutoff = 580usize;
    let base_universe = [
        build_synthetic_1h_series(610, 0.1),
        build_synthetic_1h_series(610, 0.5),
        build_synthetic_1h_series(610, 1.1),
        build_synthetic_1h_series(610, 1.7),
        build_synthetic_1h_series(610, 2.3),
        build_synthetic_1h_series(610, 2.9),
    ];

    // Baseline: signals computed on prefix 0..=cutoff (581 bars)
    let prefix_universe: Vec<Vec<Candle>> = base_universe
        .iter()
        .map(|series| series[..=cutoff].to_vec())
        .collect();
    let base_sig = compute_b2_01_signals(&prefix_universe)?;

    // Perturbed: wildly mutate bars after cutoff AND append 40 future bars beyond 610
    let server_time_at_cutoff = base_universe[0][cutoff].open_ts_ms + ONE_HOUR_MS;
    let mut perturbed_filtered: Vec<Vec<Candle>> = Vec::with_capacity(base_universe.len());
    for (sym_idx, sym_series) in base_universe.iter().enumerate() {
        let mut s = sym_series.clone();
        for (j, bar) in s.iter_mut().enumerate().skip(cutoff + 1) {
            let mult = 5.0 + (j as f64) * 0.25 + (sym_idx as f64);
            bar.open *= mult;
            bar.high = bar.open * 1.5;
            bar.low = bar.open * 0.5;
            bar.close = bar.open * 1.3;
            bar.volume *= 100.0;
        }
        let last_ts = s.last().ok_or("non-empty series")?.open_ts_ms;
        for extra in 1..=40i64 {
            let p = 9999.0 + (extra as f64) * 50.0;
            s.push(mk_candle(
                last_ts + extra * ONE_HOUR_MS,
                p,
                p + 500.0,
                p - 500.0,
                p + 200.0,
                999.0,
                999.0 * p,
            ));
        }

        // Verify per-bar indicator series up to cutoff are bit-identical even when evaluated on full 650-bar slice
        let vols_orig =
            garman_klass_ewma_vol(&prefix_universe[sym_idx], B2_01_N_EFF, B2_01_BARS_PER_DAY)?;
        let vols_full = garman_klass_ewma_vol(&s, B2_01_N_EFF, B2_01_BARS_PER_DAY)?;
        let closes_orig: Vec<f64> = prefix_universe[sym_idx].iter().map(|c| c.close).collect();
        let sb_orig: Vec<f64> = vols_orig.iter().map(|v| v.sigma_bar).collect();
        let closes_full: Vec<f64> = s.iter().map(|c| c.close).collect();
        let sb_full: Vec<f64> = vols_full.iter().map(|v| v.sigma_bar).collect();

        let mom_orig = tsmom_multi_horizon(&closes_orig, &sb_orig, &B2_01_LOOKBACKS)?;
        let mom_full = tsmom_multi_horizon(&closes_full, &sb_full, &B2_01_LOOKBACKS)?;

        for t in 0..=cutoff {
            assert_eq!(
                vols_orig[t].sigma_bar.to_bits(),
                vols_full[t].sigma_bar.to_bits(),
                "sigma_bar look-ahead detected at sym={sym_idx}, t={t}"
            );
            assert_eq!(
                vols_orig[t].sigma_ann.to_bits(),
                vols_full[t].sigma_ann.to_bits(),
                "sigma_ann look-ahead detected at sym={sym_idx}, t={t}"
            );
            assert_eq!(
                mom_orig[t].map(f64::to_bits),
                mom_full[t].map(f64::to_bits),
                "tsmom look-ahead detected at sym={sym_idx}, t={t}"
            );
        }

        let closed = filter_strictly_closed_1h(&s, server_time_at_cutoff)?;
        perturbed_filtered.push(closed);
    }

    let pert_sig = compute_b2_01_signals(&perturbed_filtered)?;

    assert_eq!(base_sig.last_open_ts_ms, pert_sig.last_open_ts_ms);
    assert_eq!(base_sig.last_close_ts_ms, pert_sig.last_close_ts_ms);
    for i in 0..base_universe.len() {
        assert_eq!(
            base_sig.sigma_bar[i].to_bits(),
            pert_sig.sigma_bar[i].to_bits()
        );
        assert_eq!(
            base_sig.sigma_ann[i].to_bits(),
            pert_sig.sigma_ann[i].to_bits()
        );
        assert_eq!(base_sig.tsmom[i].to_bits(), pert_sig.tsmom[i].to_bits());
        assert_eq!(
            base_sig.raw_weights[i].to_bits(),
            pert_sig.raw_weights[i].to_bits()
        );
        assert_eq!(
            base_sig.target_weights[i].to_bits(),
            pert_sig.target_weights[i].to_bits()
        );
    }

    Ok(())
}

#[test]
fn spot_v5_asymmetric_fee_accounting_and_zero_drift() -> TestResult {
    let n = 6usize;
    let btc_id = SymbolId(0);
    let mut ledger = SpotPortfolioLedger::new(Money1e8(100_000_000_000), n)?; // 1000.00 USDT
    let prices_buy = vec![Price1e8(10_000_000_000); n]; // 100.00 USDT

    // Buy 500.00 USDT -> gross 5.00000000 BTC, fee_base = 0.00500000 BTC,
    // base_precision = 0.01 -> (5.000 - 0.005) = 4.995 floored to 0.01 => 4.99 BTC!
    ledger.apply_buy_fill(
        btc_id,
        Money1e8(50_000_000_000),
        Qty1e8(500_000_000),
        Qty1e8(500_000),
        Qty1e8(1_000_000),
    )?;

    assert_eq!(ledger.cash_1e8(), Money1e8(50_000_000_000));
    assert_eq!(ledger.position(btc_id)?.qty_1e8, Qty1e8(499_000_000));
    assert_eq!(
        ledger.position(btc_id)?.cost_basis_usdt_1e8,
        Money1e8(50_000_000_000)
    );
    assert_eq!(ledger.cum_buy_fees_usdt_est_1e8(), Money1e8(50_000_000));
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&prices_buy)?, 0);

    // Partial sell 2.00 BTC at 120.00 USDT -> gross 240.00 USDT, fee 0.24 USDT in USDT
    let mut prices_sell = vec![Price1e8(10_000_000_000); n];
    prices_sell[btc_id.index()] = Price1e8(12_000_000_000);

    ledger.apply_sell_fill(
        btc_id,
        "BTCUSDT",
        Qty1e8(200_000_000),
        Money1e8(24_000_000_000),
        Money1e8(24_000_000),
    )?;

    // Closed-form released cost: round(50_000_000_000 * 200_000_000 / 499_000_000)
    let expected_released_cost = (50_000_000_000i128 * 200_000_000 + 249_500_000) / 499_000_000;
    let expected_gross_pnl = 24_000_000_000i128 - expected_released_cost;
    let expected_net_pnl = expected_gross_pnl - 24_000_000i128;

    assert_eq!(
        ledger.cash_1e8(),
        Money1e8(50_000_000_000 + 24_000_000_000 - 24_000_000)
    );
    assert_eq!(ledger.position(btc_id)?.qty_1e8, Qty1e8(299_000_000));
    assert_eq!(
        ledger.position(btc_id)?.cost_basis_usdt_1e8,
        Money1e8(50_000_000_000 - expected_released_cost)
    );
    assert_eq!(
        ledger.realized_pnl_gross_1e8(),
        Money1e8(expected_gross_pnl)
    );
    assert_eq!(ledger.cum_sell_fees_usdt_1e8(), Money1e8(24_000_000));
    assert_eq!(ledger.realized_pnl_net_1e8(), Money1e8(expected_net_pnl));
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&prices_sell)?, 0);

    Ok(())
}

#[test]
fn strict_sell_first_buy_second_with_zero_initial_cash_and_reserve() -> TestResult {
    let universe = Universe::default_universe()?;
    let n = universe.len();
    let rules = default_rules(&universe);
    let prices = vec![
        Price1e8(10_000_000_000),  // BTC = $100
        Price1e8(10_000_000_000),  // ETH = $100
        Price1e8(10_000_000_000),  // SOL = $100
        Price1e8(10_000_000_000),  // LINK = $100
        Price1e8(2_000_000_000),   // AVAX = $20
        Price1e8(250_000_000_000), // XAUT = $2500
    ];

    // Start with $0 cash and 20.0 AVAX ($400) at index 4; targets are BTC (idx 0), ETH (idx 1), SOL (idx 2)
    let mut positions = vec![PositionState::default(); n];
    positions[4] = PositionState {
        qty_1e8: Qty1e8(2_000_000_000),
        cost_basis_usdt_1e8: Money1e8(40_000_000_000),
    };
    let current_weights = [0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let target_weights = [0.40, 0.40, 0.20, 0.0, 0.0, 0.0];

    let orders = plan_rebalance_orders(&RebalancePlanInput {
        universe: &universe,
        cash_1e8: Money1e8::ZERO,
        positions: &positions,
        prices_1e8: &prices,
        rules: &rules,
        target_weights: &target_weights,
        current_weights: &current_weights,
        fee_rate: DEFAULT_SPOT_FEE_RATE, // 10 bps
        allow_buys: true,
    })?;

    assert_eq!(orders.len(), 4);
    assert_eq!(orders[0].side, OrderSide::Sell);
    assert_eq!(orders[0].symbol.as_str(), "AVAXUSDT");
    assert!(orders[0].full_liquidation);

    // Every Buy must appear strictly after all Sells
    let first_buy_pos = orders
        .iter()
        .position(|o| o.side == OrderSide::Buy)
        .ok_or("expected Buy orders")?;
    assert!(orders[..first_buy_pos]
        .iter()
        .all(|o| o.side == OrderSide::Sell));
    assert!(orders[first_buy_pos..]
        .iter()
        .all(|o| o.side == OrderSide::Buy));

    // Closed-form projected post-sell cash minus 0.3% (30 bps) reserve:
    let expected_budget = 39_840_120_000i128;
    let total_desired = 40_000_000_000i128;
    let exp_btc = (16_000_000_000i128 * expected_budget) / total_desired;
    let exp_eth = (16_000_000_000i128 * expected_budget) / total_desired;
    let exp_sol = (8_000_000_000i128 * expected_budget) / total_desired;

    assert_eq!(orders[1].symbol.as_str(), "BTCUSDT");
    assert_eq!(orders[1].quote_spend_1e8, Money1e8(exp_btc));
    assert_eq!(orders[2].symbol.as_str(), "ETHUSDT");
    assert_eq!(orders[2].quote_spend_1e8, Money1e8(exp_eth));
    assert_eq!(orders[3].symbol.as_str(), "SOLUSDT");
    assert_eq!(orders[3].quote_spend_1e8, Money1e8(exp_sol));

    let total_buy_spend: i128 = orders[1..].iter().map(|o| o.quote_spend_1e8.raw()).sum();
    assert!(total_buy_spend <= expected_budget);

    Ok(())
}

#[test]
fn external_deposit_plus_50_usdt_is_neutral_to_twr_and_trading_pnl() -> TestResult {
    let n = 6usize;
    let eth_id = SymbolId(1);
    let mut ledger = SpotPortfolioLedger::new(Money1e8(10_000_000_000), n)?; // $100.00
    let p_entry = vec![Price1e8(5_000_000_000); n]; // $50.00

    ledger.apply_buy_fill(
        eth_id,
        Money1e8(6_000_000_000), // $60.00
        Qty1e8(120_000_000),     // 1.20 ETH
        Qty1e8(120_000),         // 0.0012 ETH fee
        Qty1e8(100_000),         // step 0.001 -> net 1.198 ETH
    )?;
    ledger.assert_zero_drift(&p_entry)?;

    // Mark at +25% ($62.50) and realize partial gain
    let p_up = vec![Price1e8(6_250_000_000); n];
    assert!(ledger.mark_to_market(&p_up)?.is_none());

    ledger.apply_sell_fill(
        eth_id,
        "ETHUSDT",
        Qty1e8(50_000_000),      // 0.50 ETH
        Money1e8(3_125_000_000), // $31.25
        Money1e8(3_125_000),     // $0.03125 fee
    )?;

    // Mark at $65.00 before external deposit
    let p_mark = vec![Price1e8(6_500_000_000); n];
    assert!(ledger.mark_to_market(&p_mark)?.is_none());

    let twr_before = ledger.twr_index_1e10();
    let peak_before = ledger.twr_peak_1e10();
    let trading_pnl_before = ledger
        .realized_pnl_net_1e8()
        .checked_add(ledger.unrealized_pnl_1e8(&p_mark)?)?;
    let deposits_before = ledger.total_deposits_1e8();
    let cash_before = ledger.cash_1e8();

    let deposit = Money1e8(5_000_000_000); // +$50.00
    let events = ledger.record_external_deposit(deposit, &p_mark)?;
    assert_eq!(
        events,
        vec![DomainEvent::ExternalDepositRecorded {
            delta_1e8: deposit,
            new_total_deposits_1e8: deposits_before.checked_add(deposit)?,
        }]
    );

    let trading_pnl_after = ledger
        .realized_pnl_net_1e8()
        .checked_add(ledger.unrealized_pnl_1e8(&p_mark)?)?;

    assert_eq!(ledger.twr_index_1e10(), twr_before);
    assert_eq!(ledger.twr_peak_1e10(), peak_before);
    assert_eq!(trading_pnl_after, trading_pnl_before);
    assert_eq!(ledger.cash_1e8(), cash_before.checked_add(deposit)?);
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&p_mark)?, 0);

    Ok(())
}

#[test]
fn anti_dust_escalation_and_below_5_usdt_buy_skipped() -> TestResult {
    let universe = Universe::default_universe()?;
    let n = universe.len();
    let rules = default_rules(&universe);
    let prices = vec![Price1e8(10_000_000_000); n]; // $100

    // Case 1: Anti-dust sell escalation (1.04 ETH = $104, target 0.03 = $3.12 remainder < $5)
    let mut pos_dust = vec![PositionState::default(); n];
    pos_dust[1] = PositionState {
        qty_1e8: Qty1e8(104_000_000),
        cost_basis_usdt_1e8: Money1e8(10_400_000_000),
    };
    let orders_dust = plan_rebalance_orders(&RebalancePlanInput {
        universe: &universe,
        cash_1e8: Money1e8::ZERO,
        positions: &pos_dust,
        prices_1e8: &prices,
        rules: &rules,
        target_weights: &[0.0, 0.03, 0.0, 0.0, 0.0, 0.0],
        current_weights: &[0.0, 1.0, 0.0, 0.0, 0.0, 0.0],
        fee_rate: DEFAULT_SPOT_FEE_RATE,
        allow_buys: true,
    })?;
    assert_eq!(orders_dust.len(), 1);
    assert_eq!(orders_dust[0].side, OrderSide::Sell);
    assert!(orders_dust[0].full_liquidation);
    assert_eq!(orders_dust[0].base_qty_1e8, Qty1e8(104_000_000));

    // Case 2: < $5 buy skipped cleanly
    let pos_empty = vec![PositionState::default(); n];
    let orders_small_buy = plan_rebalance_orders(&RebalancePlanInput {
        universe: &universe,
        cash_1e8: Money1e8(5_000_000_000), // $50.00
        positions: &pos_empty,
        prices_1e8: &prices,
        rules: &rules,
        target_weights: &[0.09, 0.0, 0.0, 0.0, 0.0, 0.0],
        current_weights: &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        fee_rate: DEFAULT_SPOT_FEE_RATE,
        allow_buys: true,
    })?;
    assert!(orders_small_buy.is_empty());

    Ok(())
}

#[test]
fn hard_drawdown_halt_strictly_above_25_percent() -> TestResult {
    let n = 6usize;
    let sol_id = SymbolId(2);
    let mut ledger = SpotPortfolioLedger::new(Money1e8(100_000_000_000), n)?; // $1000
    ledger.apply_buy_fill(
        sol_id,
        Money1e8(100_000_000_000),
        Qty1e8(1_000_000_000), // 10 SOL @ $100
        Qty1e8::ZERO,
        Qty1e8(100_000),
    )?;

    // Exactly 25.00% drawdown -> must NOT halt
    let p_25 = vec![Price1e8(7_500_000_000); n];
    assert!(ledger.mark_to_market(&p_25)?.is_none());
    assert!(!ledger.is_halted());

    // 25.01% drawdown ($74.99 * 10 = $749.90) -> must emit HardDrawdownHalt and halt
    let p_over_25 = vec![Price1e8(7_499_000_000); n];
    let ev = ledger.mark_to_market(&p_over_25)?;
    assert!(matches!(
        ev,
        Some(DomainEvent::HardDrawdownHalt { drawdown_1e10, .. })
            if drawdown_1e10 > 2_500_000_000
    ));
    assert!(ledger.is_halted());

    // Verify zero drift even when halted
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&p_over_25)?, 0);

    Ok(())
}

#[test]
fn xaut_low_volatility_regime_floor_wmax_and_lmax_rescaling_closed_form() -> TestResult {
    // Verify frozen constants: SIGMA_TARGET/4 = 0.125, VOL_FLOOR_ANN = 0.15, W_MAX = 0.40, L_MAX = 1.00
    assert!((SIGMA_TARGET / 4.0 - 0.125).abs() < 1e-15);
    assert!((VOL_FLOOR_ANN - 0.15).abs() < 1e-15);

    // 1) Low-volatility regime XAUTUSDT (sigma_ann = 12% < 15% floor), fixed 0.125 numerator (NOT / N)
    let sigma_12 = [0.25, 0.30, 0.35, 0.40, 0.25, 0.12];
    let tsmom_unclamped = [0.0, 0.0, 0.0, 0.0, 0.0, 0.30];
    let (raw_a, w_a) = compute_vol_targeted_weights(&sigma_12, &tsmom_unclamped)?;
    // (0.125 / max(0.12, 0.15)) * 0.30 = (0.125 / 0.15) * 0.30 = 0.25
    assert!((raw_a[5] - 0.25).abs() < 1e-13);
    assert!((w_a[5] - 0.25).abs() < 1e-13);

    // 2) Low-volatility regime XAUTUSDT (sigma_ann = 12%), high signal -> clamped to W_MAX = 0.40
    let tsmom_capped = [0.0, 0.0, 0.0, 0.0, 0.0, 0.72];
    let (raw_b, w_b) = compute_vol_targeted_weights(&sigma_12, &tsmom_capped)?;
    assert!((raw_b[5] - W_MAX).abs() < 1e-13);
    assert!((w_b[5] - W_MAX).abs() < 1e-13);

    // 3) Median XAUTUSDT volatility regime (sigma_ann = 19.4% > 15% floor)
    let sigma_194 = [0.50, 0.50, 0.50, 0.50, 0.50, 0.194];
    let tsmom_194_unclamped = [0.0, 0.0, 0.0, 0.0, 0.0, 0.40];
    let (raw_c, w_c) = compute_vol_targeted_weights(&sigma_194, &tsmom_194_unclamped)?;
    let expected_194 = (0.125 / 0.194) * 0.40;
    assert!((raw_c[5] - expected_194).abs() < 1e-13);
    assert!((w_c[5] - expected_194).abs() < 1e-13);

    let tsmom_194_capped = [0.0, 0.0, 0.0, 0.0, 0.0, 0.80];
    let (raw_d, w_d) = compute_vol_targeted_weights(&sigma_194, &tsmom_194_capped)?;
    assert!((raw_d[5] - W_MAX).abs() < 1e-13);
    assert!((w_d[5] - W_MAX).abs() < 1e-13);

    // 4) 6-pair (5P + XAUTUSDT) proportional rescaling when sum(raw) > L_MAX = 1.00
    let sigma_all = [0.25, 0.30, 0.40, 0.50, 0.25, 0.12];
    let tsmom_all = [0.90, 0.80, 0.80, 0.90, 0.60, 0.72];
    let (raw_all, w_all) = compute_vol_targeted_weights(&sigma_all, &tsmom_all)?;

    let expected_raw = [
        0.40,                  // (0.125/0.25)*0.90 = 0.45 -> W_MAX
        (0.125 / 0.30) * 0.80, // 0.3333333333333333
        0.25,                  // (0.125/0.40)*0.80
        0.225,                 // (0.125/0.50)*0.90
        0.30,                  // (0.125/0.25)*0.60
        0.40,                  // (0.125/0.15)*0.72 = 0.60 -> W_MAX
    ];
    let expected_sum: f64 = expected_raw.iter().sum();
    let expected_scale = L_MAX / expected_sum;
    for i in 0..6 {
        assert!((raw_all[i] - expected_raw[i]).abs() < 1e-13);
        assert!((w_all[i] - expected_raw[i] * expected_scale).abs() < 1e-13);
    }
    let total_w: f64 = w_all.iter().sum();
    assert!((total_w - L_MAX).abs() < 1e-12);

    Ok(())
}

#[test]
fn universe_validation_fail_closed_and_variable_n_accounting() -> TestResult {
    // 1) Default 6-pair universe & base_coin extraction (XAUTUSDT -> XAUT)
    let default_u = Universe::default_universe()?;
    assert_eq!(default_u.len(), 6);
    assert_eq!(
        default_u.as_strings(),
        vec!["BTCUSDT", "ETHUSDT", "SOLUSDT", "LINKUSDT", "AVAXUSDT", "XAUTUSDT"]
    );
    let xaut = default_u
        .get(SymbolId(5))
        .ok_or("missing index 5 XAUTUSDT")?;
    assert_eq!(xaut.as_str(), "XAUTUSDT");
    assert_eq!(xaut.base_coin(), "XAUT");

    // 2) Fail-Closed rejections for invalid universes & symbols
    assert!(matches!(
        Universe::new(Vec::new()),
        Err(DomainError::InvalidUniverse(_))
    ));
    for bad_csv in [
        "",
        "   ",
        "BTCUSDT,",
        ",BTCUSDT",
        "BTCUSDT,,ETHUSDT",
        "BTCUSDT,BTCUSDT",
        "BTCUSDT,btcusdt",
        "USDT",
        "BTCUSDC",
        "XAUTUSD",
        "ETHBTC",
        "AUSDT",                 // len 5 < 6
        "ABCDEFGHIJKLMNOPQUSDT", // len 21 > 20
        "BTC-USDT",
        "BTC_USDT",
    ] {
        assert!(
            matches!(
                Universe::parse_csv(bad_csv),
                Err(DomainError::InvalidUniverse(_))
            ),
            "expected InvalidUniverse for '{bad_csv}'"
        );
    }

    // Strict constructor rejects lowercase
    assert!(matches!(
        AssetSymbol::new("xautusdt"),
        Err(DomainError::InvalidUniverse(_))
    ));

    // > 20 assets rejected fail-closed
    let twenty_one: Vec<String> = (1..=21).map(|i| format!("AST{i:02}USDT")).collect();
    assert!(matches!(
        Universe::from_strict_strs(&twenty_one),
        Err(DomainError::InvalidUniverse(_))
    ));

    // 3) Variable N = 1, 6, 20 signals + Drift == 0 accounting + orderLinkId <= 36 chars
    let mut base_1h = Vec::with_capacity(MIN_CLOSED_1H_CANDLES);
    for k in 0..MIN_CLOSED_1H_CANDLES {
        let p = 100.0 + (k as f64) * 0.05;
        base_1h.push(mk_candle(
            (k as i64) * ONE_HOUR_MS,
            p,
            p + 1.0,
            p - 0.5,
            p + 0.2,
            10.0,
            10.0 * p,
        ));
    }

    for n in [1usize, 6usize, MAX_UNIVERSE_ASSETS] {
        let sym_strs: Vec<String> = (0..n)
            .map(|i| {
                if n == 20 && i == 19 {
                    "VERYLONGASSET123USDT".to_string() // 20 chars max bound
                } else {
                    format!("COIN{i:02}USDT")
                }
            })
            .collect();
        let u = Universe::from_strict_strs(&sym_strs)?;
        assert_eq!(u.len(), n);

        let series = vec![base_1h.clone(); n];
        let sig = compute_b2_01_signals(&series)?;
        assert_eq!(sig.target_weights.len(), n);
        assert!(sig.target_weights.iter().sum::<f64>() <= L_MAX + 1e-12);

        let rules = default_rules(&u);
        let prices = vec![Price1e8(10_000_000_000); n];
        let mut ledger = SpotPortfolioLedger::new(Money1e8(100_000_000_000), n)?;
        let current_w = ledger.current_weights(&prices)?;
        let planned = plan_rebalance_orders(&RebalancePlanInput {
            universe: &u,
            cash_1e8: ledger.cash_1e8(),
            positions: ledger.positions(),
            prices_1e8: &prices,
            rules: &rules,
            target_weights: &sig.target_weights,
            current_weights: &current_w,
            fee_rate: DEFAULT_SPOT_FEE_RATE,
            allow_buys: true,
        })?;
        for ord in &planned {
            let link_id = make_order_link_id(1_728_000_000_000, &ord.symbol, ord.side);
            assert!(
                link_id.len() <= 36,
                "orderLinkId '{}' exceeds 36 chars",
                link_id
            );
            ledger.apply_buy_fill(
                ord.symbol_id,
                ord.quote_spend_1e8,
                ord.base_qty_1e8,
                Qty1e8::ZERO,
                rules[ord.symbol_id.index()].base_precision,
            )?;
        }
        assert_eq!(ledger.drift_book_1e8()?, 0);
        assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);
    }

    Ok(())
}

#[test]
fn post_trim_two_hour_sequence_9_6_to_1_6_to_0_liquidates_fully_zero_drift() -> TestResult {
    let universe = Universe::default_universe()?;
    let n = universe.len();
    let link_id = SymbolId(3);
    let rules: Vec<InstrumentRules> = universe
        .symbols()
        .iter()
        .map(|sym| mk_rule(sym, 100_000, 100_000, 500_000_000)) // step 0.001, min_qty 0.001, min_amt $5.00
        .collect();
    let prices = vec![
        Price1e8(10_000_000_000),  // BTC = $100.00
        Price1e8(10_000_000_000),  // ETH = $100.00
        Price1e8(10_000_000_000),  // SOL = $100.00
        Price1e8(1_000_000_000),   // LINK = $10.00
        Price1e8(2_000_000_000),   // AVAX = $20.00
        Price1e8(250_000_000_000), // XAUT = $2,500.00
    ];

    // Setup: $1,060.00 initial cash; open 10.176 LINK ($101.76 = 9.6%) with zero buy fee
    let mut ledger = SpotPortfolioLedger::new(Money1e8(106_000_000_000), n)?;
    ledger.apply_buy_fill(
        link_id,
        Money1e8(10_176_000_000),
        Qty1e8(1_017_600_000),
        Qty1e8::ZERO,
        rules[link_id.index()].base_precision,
    )?;
    assert_eq!(ledger.cash_1e8(), Money1e8(95_824_000_000));
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);

    let w0 = ledger.current_weights(&prices)?;
    assert!((w0[link_id.index()] - 0.096).abs() < 1e-12);

    // Hour 1: target_w[3] = 0.016 (partial trim 9.6% -> 1.6%)
    let target_h1 = [0.0, 0.0, 0.0, 0.016, 0.0, 0.0];
    let orders_h1 = plan_rebalance_orders(&RebalancePlanInput {
        universe: &universe,
        cash_1e8: ledger.cash_1e8(),
        positions: ledger.positions(),
        prices_1e8: &prices,
        rules: &rules,
        target_weights: &target_h1,
        current_weights: &w0,
        fee_rate: DEFAULT_SPOT_FEE_RATE,
        allow_buys: true,
    })?;
    assert_eq!(orders_h1.len(), 1);
    assert_eq!(orders_h1[0].side, OrderSide::Sell);
    assert_eq!(orders_h1[0].symbol_id, link_id);
    assert!(!orders_h1[0].full_liquidation);
    assert_eq!(orders_h1[0].base_qty_1e8, Qty1e8(848_000_000)); // 8.480 LINK
    assert_eq!(orders_h1[0].quote_spend_1e8, Money1e8(8_480_000_000));

    let fee_h1 = Money1e8(mul_div_round(
        orders_h1[0].quote_spend_1e8.raw(),
        10,
        10_000,
    )?);
    assert_eq!(fee_h1, Money1e8(8_480_000));
    ledger.apply_sell_fill(
        link_id,
        "LINKUSDT",
        orders_h1[0].base_qty_1e8,
        orders_h1[0].quote_spend_1e8,
        fee_h1,
    )?;

    assert_eq!(ledger.position(link_id)?.qty_1e8, Qty1e8(169_600_000)); // 1.696 LINK ($16.96)
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);

    let w1 = ledger.current_weights(&prices)?;
    assert!(
        w1[link_id.index()] > 0.015 && w1[link_id.index()] < 0.020,
        "expected LINK weight strictly in (0.015, 0.020), got {}",
        w1[link_id.index()]
    );

    // Hour 2: TSMOM <= 0 -> target_w[3] = 0.0; sub-2% position must liquidate fully
    let target_h2 = [0.0; 6];
    let orders_h2 = plan_rebalance_orders(&RebalancePlanInput {
        universe: &universe,
        cash_1e8: ledger.cash_1e8(),
        positions: ledger.positions(),
        prices_1e8: &prices,
        rules: &rules,
        target_weights: &target_h2,
        current_weights: &w1,
        fee_rate: DEFAULT_SPOT_FEE_RATE,
        allow_buys: true,
    })?;
    assert_eq!(orders_h2.len(), 1);
    assert_eq!(orders_h2[0].side, OrderSide::Sell);
    assert_eq!(orders_h2[0].symbol_id, link_id);
    assert!(orders_h2[0].full_liquidation);
    assert_eq!(orders_h2[0].base_qty_1e8, Qty1e8(169_600_000));
    assert_eq!(orders_h2[0].quote_spend_1e8, Money1e8(1_696_000_000));

    let fee_h2 = Money1e8(mul_div_round(
        orders_h2[0].quote_spend_1e8.raw(),
        10,
        10_000,
    )?);
    assert_eq!(fee_h2, Money1e8(1_696_000));
    ledger.apply_sell_fill(
        link_id,
        "LINKUSDT",
        orders_h2[0].base_qty_1e8,
        orders_h2[0].quote_spend_1e8,
        fee_h2,
    )?;

    assert_eq!(ledger.position(link_id)?.qty_1e8, Qty1e8::ZERO);
    assert_eq!(
        ledger.position(link_id)?.cost_basis_usdt_1e8,
        Money1e8::ZERO
    );
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);

    Ok(())
}

#[test]
fn cash_constrained_buy_1_15_pct_then_zero_target_liquidates_fully_zero_drift() -> TestResult {
    let universe = Universe::default_universe()?;
    let n = universe.len();
    let xaut_id = SymbolId(5);

    let rules: Vec<InstrumentRules> = universe
        .symbols()
        .iter()
        .enumerate()
        .map(|(idx, sym)| {
            if idx == xaut_id.index() {
                mk_rule(sym, 1_000, 1_000, 500_000_000) // step 0.00001, min_amt $5.00
            } else {
                mk_rule(sym, 10_000, 10_000, 500_000_000) // step 0.0001, min_amt $5.00
            }
        })
        .collect();

    let prices = vec![
        Price1e8(10_000_000_000),  // BTC = $100.00
        Price1e8(10_000_000_000),  // ETH = $100.00
        Price1e8(10_000_000_000),  // SOL = $100.00
        Price1e8(10_000_000_000),  // LINK = $100.00
        Price1e8(10_000_000_000),  // AVAX = $100.00
        Price1e8(250_000_000_000), // XAUT = $2,500.00
    ];

    // Total equity $1,060.00: 5 pairs hold $1,047.81 (98.85%), leaving $12.19 free cash
    let mut ledger = SpotPortfolioLedger::new(Money1e8(106_000_000_000), n)?;
    let initial_qtys = [
        209_560_000i128, // 2.0956 ($209.56)
        209_560_000i128, // 2.0956 ($209.56)
        209_560_000i128, // 2.0956 ($209.56)
        209_560_000i128, // 2.0956 ($209.56)
        209_570_000i128, // 2.0957 ($209.57)
    ];
    for (idx, &qty) in initial_qtys.iter().enumerate() {
        let quote_spent = Money1e8(mul_div_floor_nonneg(qty, prices[idx].raw(), SCALE_1E8)?);
        ledger.apply_buy_fill(
            SymbolId(idx),
            quote_spent,
            Qty1e8(qty),
            Qty1e8::ZERO,
            rules[idx].base_precision,
        )?;
    }
    assert_eq!(ledger.cash_1e8(), Money1e8(1_219_000_000)); // $12.19
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);

    // Hour 1: 5 existing pairs are inside deadband (|0.17 - 0.1977| < 0.08); XAUT triggers cash-constrained Buy
    let w_pre = ledger.current_weights(&prices)?;
    let target_h1 = [0.17, 0.17, 0.17, 0.17, 0.17, 0.15];
    let orders_h1 = plan_rebalance_orders(&RebalancePlanInput {
        universe: &universe,
        cash_1e8: ledger.cash_1e8(),
        positions: ledger.positions(),
        prices_1e8: &prices,
        rules: &rules,
        target_weights: &target_h1,
        current_weights: &w_pre,
        fee_rate: DEFAULT_SPOT_FEE_RATE,
        allow_buys: true,
    })?;
    assert_eq!(orders_h1.len(), 1);
    assert_eq!(orders_h1[0].side, OrderSide::Buy);
    assert_eq!(orders_h1[0].symbol_id, xaut_id);
    assert_eq!(orders_h1[0].symbol.as_str(), "XAUTUSDT");
    assert_eq!(orders_h1[0].quote_spend_1e8, Money1e8(1_215_343_000));

    let gross_base = Qty1e8(mul_div_floor_nonneg(
        orders_h1[0].quote_spend_1e8.raw(),
        SCALE_1E8,
        prices[xaut_id.index()].raw(),
    )?);
    let fee_base = Qty1e8(mul_div_floor_nonneg(gross_base.raw(), 10, 10_000)?);
    ledger.apply_buy_fill(
        xaut_id,
        orders_h1[0].quote_spend_1e8,
        gross_base,
        fee_base,
        rules[xaut_id.index()].base_precision,
    )?;

    assert_eq!(ledger.position(xaut_id)?.qty_1e8, Qty1e8(485_000)); // 0.00485 XAUT ($12.125 MTM)
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);

    let w_post_h1 = ledger.current_weights(&prices)?;
    assert!(
        w_post_h1[xaut_id.index()] > (500_000_000.0 / 106_000_000_000.0)
            && w_post_h1[xaut_id.index()] < 0.020,
        "expected XAUT weight strictly in ($5/$1060, 0.020), got {}",
        w_post_h1[xaut_id.index()]
    );

    // Hour 2: XAUT target drops to 0.0 -> full liquidation of ~1.14% position
    let target_h2 = [0.17, 0.17, 0.17, 0.17, 0.17, 0.0];
    let orders_h2 = plan_rebalance_orders(&RebalancePlanInput {
        universe: &universe,
        cash_1e8: ledger.cash_1e8(),
        positions: ledger.positions(),
        prices_1e8: &prices,
        rules: &rules,
        target_weights: &target_h2,
        current_weights: &w_post_h1,
        fee_rate: DEFAULT_SPOT_FEE_RATE,
        allow_buys: true,
    })?;
    assert_eq!(orders_h2.len(), 1);
    assert_eq!(orders_h2[0].side, OrderSide::Sell);
    assert_eq!(orders_h2[0].symbol_id, xaut_id);
    assert_eq!(orders_h2[0].symbol.as_str(), "XAUTUSDT");
    assert!(orders_h2[0].full_liquidation);
    assert_eq!(orders_h2[0].base_qty_1e8, Qty1e8(485_000));
    assert_eq!(orders_h2[0].quote_spend_1e8, Money1e8(1_212_500_000));

    let sell_fee_usdt = Money1e8(mul_div_round(
        orders_h2[0].quote_spend_1e8.raw(),
        10,
        10_000,
    )?);
    ledger.apply_sell_fill(
        xaut_id,
        "XAUTUSDT",
        orders_h2[0].base_qty_1e8,
        orders_h2[0].quote_spend_1e8,
        sell_fee_usdt,
    )?;

    assert_eq!(ledger.position(xaut_id)?.qty_1e8, Qty1e8::ZERO);
    assert_eq!(
        ledger.position(xaut_id)?.cost_basis_usdt_1e8,
        Money1e8::ZERO
    );
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);

    Ok(())
}

#[test]
fn sub_minimum_dust_0_06_usdt_zero_churn_across_consecutive_cycles_zero_drift() -> TestResult {
    let universe = Universe::default_universe()?;
    let n = universe.len();
    let sol_id = SymbolId(2);
    let avax_id = SymbolId(4);

    let rules: Vec<InstrumentRules> = universe
        .symbols()
        .iter()
        .map(|sym| mk_rule(sym, 100_000, 100_000, 500_000_000)) // step 0.001, min_qty 0.001, min_amt $5.00
        .collect();

    let prices = vec![
        Price1e8(10_000_000_000),  // BTC = $100.00
        Price1e8(10_000_000_000),  // ETH = $100.00
        Price1e8(10_000_000_000),  // SOL = $100.00
        Price1e8(1_000_000_000),   // LINK = $10.00
        Price1e8(2_000_000_000),   // AVAX = $20.00
        Price1e8(250_000_000_000), // XAUT = $2,500.00
    ];

    let mut positions = vec![PositionState::default(); n];
    positions[avax_id.index()] = PositionState {
        qty_1e8: Qty1e8(300_000), // 0.003 AVAX ($0.06 < $5.00 min_order_amt)
        cost_basis_usdt_1e8: Money1e8(6_000_000),
    };
    positions[sol_id.index()] = PositionState {
        qty_1e8: Qty1e8(50_000), // 0.0005 SOL (< 0.001 base_precision, $0.05)
        cost_basis_usdt_1e8: Money1e8(5_000_000),
    };

    let mut ledger = SpotPortfolioLedger::from_snapshot(
        PortfolioSnapshot {
            cash_1e8: Money1e8(105_989_000_000), // $1,059.89
            positions,
            total_deposits_1e8: Money1e8(106_000_000_000), // $1,060.00
            realized_pnl_gross_1e8: Money1e8::ZERO,
            cum_sell_fees_usdt_1e8: Money1e8::ZERO,
            cum_buy_fees_base_1e8: vec![Qty1e8::ZERO; n],
            cum_buy_fees_usdt_est_1e8: Money1e8::ZERO,
            twr_index_1e10: Rate1e10::ONE,
            twr_peak_1e10: Rate1e10::ONE,
            last_marked_equity_1e8: Money1e8(106_000_000_000),
            halted: false,
        },
        n,
    )?;
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);

    let target_zero = [0.0; 6];
    for _cycle in 0..5 {
        assert!(ledger.mark_to_market(&prices)?.is_none());
        let current_w = ledger.current_weights(&prices)?;
        let orders = plan_rebalance_orders(&RebalancePlanInput {
            universe: &universe,
            cash_1e8: ledger.cash_1e8(),
            positions: ledger.positions(),
            prices_1e8: &prices,
            rules: &rules,
            target_weights: &target_zero,
            current_weights: &current_w,
            fee_rate: DEFAULT_SPOT_FEE_RATE,
            allow_buys: true,
        })?;
        assert!(
            orders.is_empty(),
            "sub-minimum dust must produce zero churn"
        );
        assert_eq!(ledger.position(avax_id)?.qty_1e8, Qty1e8(300_000));
        assert_eq!(ledger.position(sol_id)?.qty_1e8, Qty1e8(50_000));
        assert_eq!(ledger.drift_book_1e8()?, 0);
        assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);
    }

    Ok(())
}

#[test]
fn buy_with_usdt_quote_fee_exact_accounting_and_zero_drift() -> TestResult {
    let n = 6usize;
    let btc_id = SymbolId(0);
    let mut ledger = SpotPortfolioLedger::new(Money1e8(1_000_000_000_000), n)?; // 10,000.00 USDT

    // Buy 1,000.00 USDT gross quote, 0.010055 BTC gross base, 1.00 USDT fee paid in quote,
    // base_precision = 0.0001 BTC -> floor(0.010055, 0.0001) = 0.0100 BTC (1_000_000).
    // total_outlay = 1,001.00 USDT (100_100_000_000).
    ledger.apply_buy_fill_quote_fee(
        btc_id,
        Money1e8(100_000_000_000), // 1,000.00 USDT
        Qty1e8(1_005_500),         // 0.010055 BTC
        Money1e8(100_000_000),     // 1.00 USDT quote fee
        Qty1e8(10_000),            // 0.0001 BTC step
    )?;

    assert_eq!(ledger.cash_1e8(), Money1e8(899_900_000_000)); // 8,999.00 USDT
    assert_eq!(ledger.position(btc_id)?.qty_1e8, Qty1e8(1_000_000)); // 0.0100 BTC
    assert_eq!(
        ledger.position(btc_id)?.cost_basis_usdt_1e8,
        Money1e8(100_100_000_000) // 1,001.00 USDT
    );
    assert_eq!(ledger.cum_buy_fees_base_1e8()[0], Qty1e8::ZERO);
    assert_eq!(ledger.cum_buy_fees_usdt_est_1e8(), Money1e8(100_000_000)); // 1.00 USDT
    assert_eq!(ledger.drift_book_1e8()?, 0);

    for btc_price in [
        Price1e8(9_500_000_000_000),  // $95,000
        Price1e8(10_000_000_000_000), // $100,000
        Price1e8(12_000_000_000_000), // $120,000
    ] {
        let mut prices = vec![Price1e8(10_000_000_000); n];
        prices[btc_id.index()] = btc_price;
        assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);
    }

    // Reject InsufficientCash when cash < quote_spent + fee_usdt (even if cash >= quote_spent)
    // without mutating any ledger field.
    let snap_before_err = ledger.snapshot();
    let err_strict = ledger.apply_buy_fill_quote_fee(
        btc_id,
        Money1e8(899_850_000_000), // 8,998.50 USDT < 8,999.00 USDT available cash
        Qty1e8(8_000_000),
        Money1e8(100_000_000), // + 1.00 USDT fee -> 8,999.50 USDT required
        Qty1e8(10_000),
    );
    assert_eq!(
        err_strict,
        Err(DomainError::InsufficientCash {
            required: 899_950_000_000,
            available: 899_900_000_000,
        })
    );
    let err_eq_quote = ledger.apply_buy_fill_quote_fee(
        btc_id,
        Money1e8(899_900_000_000), // exact cash == quote_spent
        Qty1e8(8_000_000),
        Money1e8(100_000_000), // + 1.00 USDT fee -> 9,000.00 USDT required
        Qty1e8(10_000),
    );
    assert_eq!(
        err_eq_quote,
        Err(DomainError::InsufficientCash {
            required: 900_000_000_000,
            available: 899_900_000_000,
        })
    );
    assert_eq!(ledger.snapshot(), snap_before_err);

    // Liquidate all 0.0100 BTC at $110,000 via standard apply_sell_fill:
    // gross_quote = 1,100.00 USDT, fee_usdt = 1.10 USDT
    ledger.apply_sell_fill(
        btc_id,
        "BTCUSDT",
        Qty1e8(1_000_000),         // 0.0100 BTC
        Money1e8(110_000_000_000), // 1,100.00 USDT
        Money1e8(110_000_000),     // 1.10 USDT
    )?;

    assert_eq!(ledger.cash_1e8(), Money1e8(1_009_790_000_000)); // 10,097.90 USDT
    assert_eq!(ledger.realized_pnl_gross_1e8(), Money1e8(9_900_000_000)); // 99.00 USDT
    assert_eq!(ledger.cum_sell_fees_usdt_1e8(), Money1e8(110_000_000)); // 1.10 USDT
    assert_eq!(ledger.realized_pnl_net_1e8(), Money1e8(9_790_000_000)); // 97.90 USDT
    assert_eq!(ledger.position(btc_id)?.qty_1e8, Qty1e8::ZERO);
    assert_eq!(ledger.position(btc_id)?.cost_basis_usdt_1e8, Money1e8::ZERO);
    assert_eq!(ledger.drift_book_1e8()?, 0);
    let mut prices_sell = vec![Price1e8(10_000_000_000); n];
    prices_sell[btc_id.index()] = Price1e8(11_000_000_000_000); // $110,000
    assert_eq!(ledger.drift_mtm_1e8(&prices_sell)?, 0);

    Ok(())
}

#[test]
fn sell_with_base_fee_partial_and_full_liquidation_zero_drift() -> TestResult {
    let n = 6usize;
    let eth_id = SymbolId(1);
    let mut ledger = SpotPortfolioLedger::new(Money1e8(1_000_000_000_000), n)?; // 10,000.00 USDT

    // Open exact 1.0000 ETH position for 2,000.00 USDT (fee_base = 0)
    ledger.apply_buy_fill(
        eth_id,
        Money1e8(200_000_000_000), // 2,000.00 USDT
        Qty1e8(100_000_000),       // 1.0000 ETH
        Qty1e8::ZERO,
        Qty1e8(10_000), // 0.0001 ETH step
    )?;
    assert_eq!(ledger.cash_1e8(), Money1e8(800_000_000_000)); // 8,000.00 USDT
    assert_eq!(ledger.position(eth_id)?.qty_1e8, Qty1e8(100_000_000));
    assert_eq!(
        ledger.position(eth_id)?.cost_basis_usdt_1e8,
        Money1e8(200_000_000_000)
    );
    assert_eq!(ledger.drift_book_1e8()?, 0);

    // Partial sell with fee paid in base asset:
    // sell_qty = 0.4000 ETH, fee_base = 0.0004 ETH -> total_base_debited = 0.4004 ETH (40_040_000)
    // gross_quote = 1,000.00 USDT
    // released_cost = round(200_000_000_000 * 40_040_000 / 100_000_000) = 80_080_000_000 (800.80 USDT)
    ledger.apply_sell_fill_base_fee(
        eth_id,
        "ETHUSDT",
        Qty1e8(40_000_000),        // 0.4000 ETH
        Money1e8(100_000_000_000), // 1,000.00 USDT
        Qty1e8(40_000),            // 0.0004 ETH base fee
    )?;

    assert_eq!(ledger.position(eth_id)?.qty_1e8, Qty1e8(59_960_000)); // 0.5996 ETH
    assert_eq!(
        ledger.position(eth_id)?.cost_basis_usdt_1e8,
        Money1e8(119_920_000_000) // 1,199.20 USDT
    );
    assert_eq!(ledger.cash_1e8(), Money1e8(900_000_000_000)); // 9,000.00 USDT
    assert_eq!(ledger.realized_pnl_gross_1e8(), Money1e8(19_920_000_000)); // 199.20 USDT
    assert_eq!(ledger.cum_sell_fees_usdt_1e8(), Money1e8::ZERO);
    assert_eq!(ledger.realized_pnl_net_1e8(), Money1e8(19_920_000_000));
    assert_eq!(ledger.drift_book_1e8()?, 0);

    for eth_price in [
        Price1e8(180_000_000_000), // $1,800.00
        Price1e8(250_000_000_000), // $2,500.00
        Price1e8(325_075_000_000), // $3,250.75
    ] {
        let mut prices = vec![Price1e8(10_000_000_000); n];
        prices[eth_id.index()] = eth_price;
        assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);
    }

    // Reject InsufficientPosition when sell_qty + fee_base > pos.qty (even when sell_qty <= pos.qty)
    // without mutating any ledger field.
    let snap_before_err = ledger.snapshot();
    let err_lt_qty = ledger.apply_sell_fill_base_fee(
        eth_id,
        "ETHUSDT",
        Qty1e8(59_950_000), // < 59_960_000 available
        Money1e8(149_875_000_000),
        Qty1e8(20_000), // total debited 59_970_000 > 59_960_000
    );
    assert_eq!(
        err_lt_qty,
        Err(DomainError::InsufficientPosition {
            symbol: "ETHUSDT".to_string(),
            required: 59_970_000,
            available: 59_960_000,
        })
    );
    let err_eq_qty = ledger.apply_sell_fill_base_fee(
        eth_id,
        "ETHUSDT",
        Qty1e8(59_960_000), // == 59_960_000 available
        Money1e8(149_900_000_000),
        Qty1e8(1), // total debited 59_960_001 > 59_960_000
    );
    assert_eq!(
        err_eq_qty,
        Err(DomainError::InsufficientPosition {
            symbol: "ETHUSDT".to_string(),
            required: 59_960_001,
            available: 59_960_000,
        })
    );
    assert_eq!(ledger.snapshot(), snap_before_err);

    // Full liquidation with fee paid in base asset:
    // sell_qty = 0.5990 ETH, fee_base = 0.0006 ETH -> total_base_debited = 0.5996 ETH == remaining_qty
    // gross_quote = 1,497.50 USDT, released_cost = 1,199.20 USDT
    ledger.apply_sell_fill_base_fee(
        eth_id,
        "ETHUSDT",
        Qty1e8(59_900_000),        // 0.5990 ETH
        Money1e8(149_750_000_000), // 1,497.50 USDT
        Qty1e8(60_000),            // 0.0006 ETH base fee
    )?;

    assert_eq!(ledger.position(eth_id)?.qty_1e8, Qty1e8::ZERO);
    assert_eq!(ledger.position(eth_id)?.cost_basis_usdt_1e8, Money1e8::ZERO);
    assert_eq!(ledger.cash_1e8(), Money1e8(1_049_750_000_000)); // 10,497.50 USDT
    assert_eq!(ledger.realized_pnl_gross_1e8(), Money1e8(49_750_000_000)); // 497.50 USDT
    assert_eq!(ledger.cum_sell_fees_usdt_1e8(), Money1e8::ZERO);
    assert_eq!(ledger.realized_pnl_net_1e8(), Money1e8(49_750_000_000));
    assert_eq!(ledger.drift_book_1e8()?, 0);
    let mut prices_liq = vec![Price1e8(10_000_000_000); n];
    prices_liq[eth_id.index()] = Price1e8(250_000_000_000); // $2,500.00
    assert_eq!(ledger.drift_mtm_1e8(&prices_liq)?, 0);

    Ok(())
}

#[test]
fn buy_fill_rejects_zero_net_qty_without_zombie_cost_basis() -> TestResult {
    let n = 6usize;
    let btc_id = SymbolId(0);
    let initial_cash = Money1e8(100_000_000_000); // 1,000.00 USDT
    let mut ledger = SpotPortfolioLedger::new(initial_cash, n)?;
    let prices = vec![Price1e8(10_000_000_000); n];
    let step = Qty1e8(100_000); // 0.001
    let snap_initial = ledger.snapshot();

    // 1) apply_buy_fill: gross - fee < base_precision (gross < step and gross >= step pushed below by fee)
    let res_below_step = ledger.apply_buy_fill(
        btc_id,
        Money1e8(500_000_000), // 5.00 USDT
        Qty1e8(50_000),        // 0.0005 gross
        Qty1e8(1_000),         // 0.00001 fee -> net 0.00049 -> floor to 0.001 = 0
        step,
    );
    assert!(matches!(
        res_below_step,
        Err(DomainError::InvalidParameter(_))
    ));
    assert_eq!(ledger.cash_1e8(), initial_cash);
    assert_eq!(ledger.position(btc_id)?.qty_1e8, Qty1e8::ZERO);
    assert_eq!(ledger.position(btc_id)?.cost_basis_usdt_1e8, Money1e8::ZERO);
    assert_eq!(ledger.snapshot(), snap_initial);
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);

    let res_fee_pushes_below_step = ledger.apply_buy_fill(
        btc_id,
        Money1e8(500_000_000),
        Qty1e8(100_000), // == step
        Qty1e8(1),       // gross - fee = 99_999 < step -> floor = 0
        step,
    );
    assert!(matches!(
        res_fee_pushes_below_step,
        Err(DomainError::InvalidParameter(_))
    ));
    assert_eq!(ledger.cash_1e8(), initial_cash);
    assert_eq!(ledger.position(btc_id)?.qty_1e8, Qty1e8::ZERO);
    assert_eq!(ledger.position(btc_id)?.cost_basis_usdt_1e8, Money1e8::ZERO);
    assert_eq!(ledger.snapshot(), snap_initial);
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);

    // 2) apply_buy_fill: fee == gross -> net_qty == 0
    let res_fee_eq_gross = ledger.apply_buy_fill(
        btc_id,
        Money1e8(500_000_000),
        Qty1e8(200_000),
        Qty1e8(200_000),
        step,
    );
    assert!(matches!(
        res_fee_eq_gross,
        Err(DomainError::InvalidParameter(_))
    ));
    assert_eq!(ledger.cash_1e8(), initial_cash);
    assert_eq!(ledger.position(btc_id)?.qty_1e8, Qty1e8::ZERO);
    assert_eq!(ledger.position(btc_id)?.cost_basis_usdt_1e8, Money1e8::ZERO);
    assert_eq!(ledger.snapshot(), snap_initial);
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);

    // 3) apply_buy_fill_quote_fee: gross < base_precision -> net_qty == 0
    let res_quote_fee_below_step = ledger.apply_buy_fill_quote_fee(
        btc_id,
        Money1e8(500_000_000),
        Qty1e8(99_999), // < step (100_000) -> floor = 0
        Money1e8(500_000),
        step,
    );
    assert!(matches!(
        res_quote_fee_below_step,
        Err(DomainError::InvalidParameter(_))
    ));
    assert_eq!(ledger.cash_1e8(), initial_cash);
    assert_eq!(ledger.position(btc_id)?.qty_1e8, Qty1e8::ZERO);
    assert_eq!(ledger.position(btc_id)?.cost_basis_usdt_1e8, Money1e8::ZERO);
    assert_eq!(ledger.snapshot(), snap_initial);
    assert_eq!(ledger.drift_book_1e8()?, 0);
    assert_eq!(ledger.drift_mtm_1e8(&prices)?, 0);

    Ok(())
}

#[test]
fn parse_decimal_1e8_and_price_from_f64_adversarial_boundaries() -> TestResult {
    assert_eq!(parse_decimal_1e8("0e2000000000")?, 0);
    assert_eq!(parse_decimal_1e8("1e-2000000000")?, 0);
    assert_eq!(parse_decimal_1e8("0.000000001e-2147483647")?, 0);
    assert_eq!(parse_decimal_1e8("-0e2147483647")?, 0);
    assert_eq!(
        Price1e8::from_f64_checked((i128::MAX as f64) / 1e8),
        Err(DomainError::ArithmeticOverflow)
    );

    Ok(())
}
