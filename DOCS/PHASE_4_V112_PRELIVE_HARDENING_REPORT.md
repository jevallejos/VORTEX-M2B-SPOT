# VORTEX-M2B-SPOT — Reporte Forense de Auditoría, Limpieza y Endurecimiento Pre-Live de Fase 4 (`v1.1.2`)

**Proyecto:** `VORTEX-M2B-SPOT` (`v1.1.2`)  
**Rama de trabajo local:** `fix/v1.1.2-prelive-hardening-and-audit` (aislada desde `main @ c290de0`; `main` intacto en `c290de0`, sin `git push` ni despliegue a Tokio)  
**Alcance:** Auditoría forense integral (Dominio, Aplicación, Infraestructura, CLI, Deploy, Tests y Documentación) + Parche Pre-Live `v1.1.2` (`FIX-1..5` + hallazgos `P0/P1/P2` reales)  
**Estrategia primaria:** `B2-01` (`1h` Spot `0x` TSMOM Vol-Targeted, `LONG_FLAT`, congelada)  
**Telemetría paralela:** `A0_4H` (`4h` UTC Shadow Book en `--paper`, congelada)  
**Venue objetivo:** Bybit Spot V5 (`UNIFIED`, sin apalancamiento, sin cortos)  
**Persistencia:** `STATE_SCHEMA_VERSION = 2` (100% retrocompatible en caliente con `v1.1.0` y `v1.1.1`)

---

## Sección 1: Resumen Ejecutivo e Inventario Exacto

### 1.1 Resumen Ejecutivo

**VEREDICTO:** **APROBADO EN RAMA LOCAL `fix/v1.1.2-prelive-hardening-and-audit` (`80/80` PRUEBAS PASS, `0` WARNINGS, `0` CAMBIOS EN `indicators.rs` / `strategy.rs`, `main` INTACTO EN `c290de0`).**

La auditoría forense de Fase A y el parche `v1.1.2` endurecen `vortex-m2b-spot` antes de cualquier promoción futura a `--live-spot`, preservando el **congelamiento matemático absoluto** de señal/ejecución (`git diff main -- src/domain/indicators.rs src/domain/strategy.rs` = `0` líneas) y el esquema JSON `STATE_SCHEMA_VERSION = 2`:

1. **FIX-1 (P1 bloqueante pre-live — Reconciliación asimétrica de polvo sub-`min_order_amt`):** `reconcile_live_wallet` (`src/application/reconcile.rs:36-135`) mantiene la guarda estricta `|diff| > base_precision` $\to$ `HALT_LOCK` para todo **faltante** (`wallet < ledger`, sin importar el monto), mientras que para **excedentes** (`wallet > ledger`) exige además que el nocional conservador `ceil((diff * price) / 1e8)` sea `>= min_order_amt`. Los residuos acumulados sub-`min_order_amt` (p. ej. `0.000013 XAUT` $\approx$ `$0.047 < $5.00` tras 3 compras) se reportan en `ReconcileReport.dust_notices` y se trazan en `logs/m2b_audit_ledger.jsonl` como `RECONCILIATION_DUST_NOTICE` sin disparar `HALT_LOCK` ni romper `Drift == 0`.
2. **FIX-2 + AUD-P0-1 (Contabilidad exacta de moneda de comisión + rechazo Fail-Closed de 3.ª moneda):** Se añaden `SpotPortfolioLedger::apply_buy_fill_quote_fee` (`src/domain/accounting.rs:453-512`) y `SpotPortfolioLedger::apply_sell_fill_base_fee` (`src/domain/accounting.rs:584-643`) preservando intactas las firmas existentes y `Drift == 0`; `apply_live_fill` (`src/application/cycle.rs:1016-1057`) despacha las 4 combinaciones `(Buy/Sell, fee_in_base=true/false)` sin conversiones sintéticas cruzadas; `bybit_spot_v5.rs` (`classify_fee_currency`, `:463-477`) rechaza fail-closed comisiones en terceras monedas (p. ej. `MNT`), monedas mixtas en fills parciales, comisiones negativas y `cumExecValue <= 0`.
3. **FIX-3 (Paridad 0.00 bps de precios vivos entre `B2-01` y `A0_4H`):** `run_shadow_4h_if_due` (`src/application/cycle.rs:630-738`) recibe `&persisted.last_prices_1e8` (los mismos `tickers` en vivo ya validados en el ciclo) para MTM, pesos, rebalanceo, simulación y `last_prices_1e8`, manteniendo `compute_a0_4h_signals(&aligned_4h)` 100% calculado sobre velas `4h` estrictamente cerradas.
4. **FIX-4 (Trazabilidad criptográfica de binario en `std` puro + parámetros compilados):** `src/infrastructure/binary_integrity.rs` (`1-347`) implementa SHA-256 (FIPS 180-4) en Rust `std` puro (`0` crates externos) sobre `std::env::current_exe()`. `vortex-m2b-spot health` y `vortex-m2b-spot status` añaden `Binary Version`, `Binary SHA256` (verificado bit a bit contra `Get-FileHash -Algorithm SHA256`) y `Strategy Params` (leídos de las constantes compiladas en `indicators.rs` y `strategy.rs`) sin alterar ni renombrar ninguna línea existente.
5. **FIX-5 (Endurecimiento e higiene de auditoría):** Guarda Fail-Closed de cambio de modo persistido (`paper <-> live-spot`), deduplicación de `HARD_DRAWDOWN_HALT`, validación pre-mutación en reconciliación y reordenamiento abort-antes-de-auditoría-externa, `Path::try_exists()` fail-closed en `state_store.rs`, redacción estricta de `TELEGRAM_BOT_TOKEN` en errores de transporte/estado en `telegram.rs`, filtrado previo de monedas no pertenecientes al universo en wallet `UNIFIED`, protección anti-DoS/overflow en `parse_decimal_1e8` y `Price1e8::from_f64_checked`, guarda `net_qty > 0` contra base de costo zombi, `rust-version = "1.74"` y protección de `/usr/local/bin/vspot` y unidades `--live-spot` en `deploy/install_tokio.sh`.

---

### 1.2 Inventario Exacto de Archivos Tocados (`file:line` y Capa DDD)

Medición directa sobre disco (`BOM=False`, `CR=0`, UTF-8 sin BOM y LF puro):

| Archivo | Acción | Capa DDD | Líneas | Bytes | Delta vs `c290de0` | Cambios Clave (`file:line`) |
|---|---|---|---:|---:|---|---|
| `src/domain/accounting.rs` | Modificado | `Domain` | 926 | 32,661 | `+127 / -0` | Guarda `net_qty > 0` (`:425-429`), `apply_buy_fill_quote_fee` (`:453-512`), `apply_sell_fill_base_fee` (`:584-643`) |
| `src/domain/types.rs` | Modificado | `Domain` | 891 | 24,968 | `+10 / -1` | Límite `>= i128::MAX as f64` (`:345`), salida temprana all-zero + `unsigned_abs()` + `break` en `parse_decimal_1e8` (`:475-505`) |
| `src/domain/error.rs` | Modificado | `Domain` | 238 | 7,584 | `+1 / -1` | Mensaje de versión agnóstico `v1.1+` en `InfraError::SchemaVersionMismatch` (`:168`) |
| `src/application/reconcile.rs` | Modificado | `Application` | 453 | 18,436 | `+315 / -14` | `ReconcileReport.dust_notices` (`:22`), validación pre-mutación (`:50-73`), `checked_abs`, reconciliación asimétrica `ceil` vs `min_order_amt` (`:90-135`), +3 tests unitarios (`:178-453`) |
| `src/application/cycle.rs` | Modificado | `Application` | 1,420 | 52,530 | `+191 / -107` | Guarda `prev_state.mode == cfg.mode` (`:171-176`), `was_halted` pre-reconcile y dedup `HardDrawdownHalt` (`:202, 355-369, 488-503`), abort `base_discrepancies` antes de auditoría externa + traza `RECONCILIATION_DUST_NOTICE` (`:226-352`), validación de fill recuperado + `last_order_ts_ms` monótono (`:419-466`), FIX-3 `prices: &[Price1e8]` en `run_shadow_4h_if_due` (`:535-544, 630-738`), FIX-2 `apply_live_fill` 4 ramas (`:1016-1057`) |
| `src/infrastructure/binary_integrity.rs` | Creado | `Infrastructure` | 347 | 9,692 | `+347 / -0` | SHA-256 FIPS 180-4 en `std` puro (`:1-214`), `current_exe_sha256_hex` (`:209-212`), `format_strategy_params_line` (`:214-230`), +4 tests NIST/streaming (`:232-347`) |
| `src/infrastructure/mod.rs` | Modificado | `Infrastructure` | 5 | 104 | `+1 / -0` | Export `pub mod binary_integrity;` (`:1`) |
| `src/infrastructure/bybit_spot_v5.rs` | Modificado | `Infrastructure` | 1,659 | 56,606 | `+266 / -45` | Filtro previo wallet `UNIFIED` (`:107-143`), `post_private_once` sanitizado + HTTP `408` incierto (`:310-322`), `exec_quote_raw > 0` + `mul_div_round` fallback (`:367-425`), `classify_fee_currency` + `resolve_execution_fee` Fail-Closed (`:463-535`), `min_order_qty/amt > 0` (`:612-624`), rechazo Buy `< $0.01` y `orderId` Fail-Closed `.unwrap_or(true)` (`:774-825`), `OrderItem.fee_currency` (`:1214`), +3 tests unitarios (`:1525-1659`) |
| `src/infrastructure/state_store.rs` | Modificado | `Infrastructure` | 879 | 29,978 | `+11 / -2` | `Path::try_exists()` Fail-Closed en `has_drain_lock` y `has_halt_lock` (`:127-141`) |
| `src/infrastructure/telegram.rs` | Modificado | `Infrastructure` | 145 | 4,626 | `+54 / -5` | `redact_and_sanitize` en `Status` y `Transport` (`:56-114`), +1 test unitario (`:125-144`) |
| `src/main.rs` | Modificado | `CLI / Composition` | 378 | 14,865 | `+21 / -4` | `Binary Version`, `Binary SHA256`, `Strategy Params` en `cmd_status` (`:113-120`) y `cmd_health` (`:298-305`), limpieza garantizada de `.health_probe_*.tmp` (`:250-266`), `.saturating_abs()` (`:280`) |
| `deploy/install_tokio.sh` | Modificado | `Deploy` | 110 | 3,844 | `+68 / -9` | Flags `--force-vspot`/`--force-service` Fail-Closed (`:4-38`), check `schema_version=1` en `primary` y `shadow` con texto `v1.1+` (`:70-75`), preservación de `/usr/local/bin/vspot` y de servicio `--live-spot` (`:92-108`) |
| `Cargo.toml` / `Cargo.lock` | Modificado | `Root / Build` | 33 / 777 | 682 / 20,119 | `+2 / -2` y `+1 / -1` | `version = "1.1.2"`, `rust-version = "1.74"`, **0** dependencias nuevas |
| `tests/domain_physics.rs` | Modificado | `Tests` | 1,558 | 57,042 | `+318 / -1` | Limpieza `let _ = SCALE_1E8;` y +4 tests deterministas FIX-2 / AUD-P1-3 / AUD-P1-4 (`:1249-1558`) |
| `tests/application_e2e_mocks.rs` | Modificado | `Tests` | 3,340 | 119,299 | `+1379 / -5` | Limpieza `.clone()` y +5 tests E2E (FIX-1 3 compras `XAUTUSDT` + asimetría, FIX-2 live non-standard fees, FIX-3 paridad `25 bps` `B2-01`/`A0_4H`, hot-load `v1.1.1`, mode mismatch + dedup `HARD_DRAWDOWN_HALT`) |
| `tests/red_team_hygiene.rs` | Modificado | `Tests` | 462 | 14,759 | `+138 / -10` | `v112_release_metadata_and_regression_guards`: versión `1.1.2`, `rust-version = "1.74"`, exacto conjunto de 6 crates, pureza `std` en `binary_integrity.rs`, guardas `main.rs`/`reconcile.rs`/`state_store.rs`, constantes congeladas `indicators.rs`/`strategy.rs` y preservación `51ea185`/`fbfdb38`/`e20cabd`/`c290de0` |
| `README.md`, `DOCS/INDEX.md`, `DOCS/RUNBOOK_TOKIO_PAPER.md`, `DOCS/PHASE_4_V112_PRELIVE_HARDENING_REPORT.md` | Modificado / Creado | `Docs` | — | — | Actualizados a `v1.1.2` + nuevo reporte Fase 4 | Documentación sincronizada con `v1.1.2` y `80/80` pruebas |

> **Archivos constitucionalmente preservados sin modificaciones (`0` líneas de diff vs `c290de0`):** `src/domain/indicators.rs`, `src/domain/strategy.rs`, `src/domain/ports.rs`, `src/domain/mod.rs`, `src/lib.rs`, `src/infrastructure/config.rs`, `deploy/vspot`, `deploy/vortex-m2b-spot.service`, `deploy/vortex-m2b-spot.timer`, `.env.example`, `.gitattributes`, `.gitignore`, `.github/workflows/ci.yml`, `DOCS/PHASE_1_ARCHITECTURE_AND_VERIFICATION_REPORT.md`, `DOCS/PHASE_2_V110_DYNAMIC_UNIVERSE_XAUT_REPORT.md` y `DOCS/PHASE_3_V111_LIQUIDATION_SLIT_FIX_REPORT.md`.

---

## Sección 2: Inventario Completo de la Auditoría de Inconsistencias y Limpieza (Fase A)

### 2.1 Hallazgos `P0 / P1` (Todos Resueltos en `v1.1.2`)

| ID | Sev. | Evidencia Pre-Fix (`file:line`) | Diagnóstico | Disposición en `v1.1.2` |
|---|---|---|---|---|
| **FIX-1** | **P1 Bloqueante** | `src/application/reconcile.rs:78-93`, `src/domain/accounting.rs:421-423`, `src/application/cycle.rs:218-288` | Truncado `floor_to_step` en `apply_buy_fill` deja residuos sub-step en billetera Bybit; tras 2–4 compras $\sum r_k > \text{base\_precision}$ disparaba falso `RECONCILIATION_MISMATCH` + `HALT_LOCK`. Además faltaba validación previa de `prices`/`rules` antes de mutar el ledger y `cycle.rs` logueaba `EXTERNAL_DEPOSIT`/`WITHDRAWAL` antes de abortar por discrepancia base. | **RESUELTO:** Reconciliación asimétrica (`diff < 0` estricto vs `diff > 0` con `ceil >= min_order_amt`), `dust_notices` + `RECONCILIATION_DUST_NOTICE`, validación pre-mutación y abort de `base_discrepancies` previo a logs externos. |
| **AUD-P0-1** | **P0** | `src/infrastructure/bybit_spot_v5.rs:344-453, 729-739` | `ccy == symbol.base_coin()` colapsaba terceras monedas de fee (p. ej. `MNT`) a `USDT`, permitía fees mixtos o negativos, ignoraba `OrderItem.feeCurrency`, omitía `exec_quote_raw > 0` y usaba `.unwrap_or(false)` para `orderId` nulo. | **RESUELTO:** `classify_fee_currency` Fail-Closed (solo `base_coin` o `USDT`), rechazo de fees mixtos/negativos y `cumExecValue <= 0`, `OrderItem.fee_currency`, `mul_div_round` en fallback de `avgPrice` y `.unwrap_or(true)` en `orderId`. |
| **AUD-P1-1** | **P1** | `src/application/cycle.rs:168-174` | `run()` no validaba `prev_state.mode == cfg.mode`, permitiendo que un `--paper` accidental sobrescribiera un estado `--live-spot` (o viceversa sobre estado flat). | **RESUELTO:** Fail-Closed con `AppError::LiveSafetyLockDenied` si `prev_state.mode != cfg.mode`. |
| **AUD-P1-2** | **P1** | `src/application/cycle.rs:291-305, 417-432` | `handle_hard_drawdown_halt` se disparaba dos veces en el mismo ciclo cuando había ventas de salida y cada hora en `--paper`; además `reconcile_live_wallet` podía cambiar `halted` antes de leer `was_halted`. | **RESUELTO:** `was_halted` muestreado previo a reconciliación y disparo estrictamente único en transición `!was_halted` / `!was_halted_post`. |
| **AUD-P1-3** | **P1** | `src/domain/types.rs:345, 491-499` | Negación `(-total_pow10)` sin chequeo para `i32::MIN` y bucle de hasta $2 \times 10^9$ iteraciones en `parse_decimal_1e8`; saturación límite $2^{127}$ en `Price1e8::from_f64_checked`. | **RESUELTO:** Salida temprana para dígitos cero, `total_pow10.unsigned_abs()` + `break` al llegar a `0`, y guarda `>= (i128::MAX as f64)`. |
| **AUD-P1-4** | **P1** | `src/domain/accounting.rs:409-443` | `apply_buy_fill` permitía `net_qty == 0` dejando `cost_basis_usdt_1e8 > 0` zombi en posición `0`. | **RESUELTO:** Guarda `net_qty.0 <= 0` $\to$ `DomainError::InvalidParameter` en `apply_buy_fill` y `apply_buy_fill_quote_fee`. |
| **AUD-P1-5** | **P1** | `src/infrastructure/state_store.rs:127-133` | `has_drain_lock()` y `has_halt_lock()` usaban `Path::exists()` (fail-open ante `EACCES`/I/O). | **RESUELTO:** Migrados a `Path::try_exists()` propagando `InfraError::Io`. |
| **AUD-P1-6** | **P1 Seguridad** | `src/infrastructure/telegram.rs:61, 85-92` | `ureq::Error::Transport` podía incluir la URL con `TELEGRAM_BOT_TOKEN` dentro de `InfraError::Notifier`; body HTTP sin acotar. | **RESUELTO:** `redact_and_sanitize` reemplaza `bot_token` por `[REDACTED]` antes de truncar a 240 caracteres y limpiar controles. |
| **AUD-P1-7** | **P1** | `src/infrastructure/bybit_spot_v5.rs:107-132, 530` | `build_wallet_snapshot_from_result` validaba monedas externas no pertenecientes al universo; `fetch_instruments_info` no verificaba `min_order_qty > 0` ni `min_order_amt > 0`. | **RESUELTO:** Filtrado normalizado por `"USDT"` y universo antes de parsear saldos; validación estricta `min_order_qty > 0 && min_order_amt > 0`. |
| **AUD-P1-8** | **P1 Hygiene** | `DOCS/AUDITORIA 30112026.txt` (untracked) | Captura temporal no rastreada con `CRLF` (`0x0D`) e IP privada del VPS dentro de `DOCS/`, bloqueando `red_team_hygiene` y ensuciando `git status`. | **RESUELTO:** Movida fuera del repositorio (preservada en scratch local, no commiteada). |

### 2.2 Hallazgos `P2` (Todos Resueltos en `v1.1.2`)

| ID | Evidencia (`file:line`) | Diagnóstico | Disposición en `v1.1.2` |
|---|---|---|---|
| **FIX-2** | `src/application/cycle.rs:944-993`, `src/domain/accounting.rs:376-516` | Conversión cruzada de comisiones en `apply_live_fill` para `Buy && !fee_in_base` y `Sell && fee_in_base` debitaba la moneda errónea respecto a la billetera. | **RESUELTO:** Despacho nativo exacto con `apply_buy_fill_quote_fee` y `apply_sell_fill_base_fee` + validaciones de entrada y acceso seguro `rules.get(...)`. |
| **FIX-3** | `src/application/cycle.rs:457-470, 587-635` | `run_shadow_4h_if_due` usaba `sym_bars.last().close` (`:00:00`) en vez de los `tickers` vivos (`:00:26`) de `B2-01` (desfase 9.7–24.3 bps). | **RESUELTO:** `run_shadow_4h_if_due` consume `&persisted.last_prices_1e8` manteniendo `compute_a0_4h_signals(&aligned_4h)` 100% sobre velas `4h` cerradas. |
| **FIX-4** | `src/main.rs:110-120, 289-315`, `Cargo.toml:3-5` | Sin trazabilidad de binario compilado ni parámetros embebidos en `health`/`status`; `rust-version = "1.71"` desalineado con `[lints]` (`>= 1.74`). | **RESUELTO:** Módulo `std` puro `binary_integrity.rs` (SHA-256 FIPS 180-4), 3 líneas nuevas aditivas en `health` y `status`, `version = "1.1.2"`, `rust-version = "1.74"`. |
| **AUD-P2-1** | `src/domain/error.rs:168`, `deploy/install_tokio.sh:22-50` | Mensajes `"v1.1.0"` obsoletos; `install_tokio.sh` ignoraba `shadow` en aviso `v1` y sobrescribía `/usr/local/bin/vspot` y servicio `--live-spot`. | **RESUELTO:** Mensajes `v1.1+`, check dual `primary`/`shadow`, preservación por defecto de `vspot` y `--live-spot` con flags `--force-vspot`/`--force-service`. |
| **AUD-P2-2** | `src/application/cycle.rs:19, 99, 353, 391, 947` | `const SCHEMA_VERSION` redundante, import inline, `last_order_ts_ms` no monótono, fill recuperado sin validar `symbol`/`side`, `.abs()` sin saturación. | **RESUELTO:** Limpieza completa, validación de `symbol`/`side` en recovery, `last_order_ts_ms` monótono y `.saturating_abs()`. |
| **AUD-P2-3** | `src/infrastructure/bybit_spot_v5.rs:305-310, 690-698` | Error body sin sanitizar y HTTP `408` no incierto en `post_private_once`; compra `< $0.01` formatearía `"0.00"`. | **RESUELTO:** `sanitize_log_prefix`, HTTP `408` marcado incierto y rechazo `< 1_000_000` (`$0.01`). |
| **AUD-P2-4** | `src/main.rs:242-257`, `tests/domain_physics.rs:711`, `tests/application_e2e_mocks.rs:1541` | Fuga de `.health_probe_*.tmp` en error de escritura; `let _ = SCALE_1E8;` y `.clone()` redundantes. | **RESUELTO:** Limpieza incondicional del probe y eliminación de líneas muertas. |

### 2.3 Hallazgos `DESCARTADOS / FUERA DE ALCANCE` (Documentados, Sin Implementar en `v1.1.2`)

1. **Archivos congelados (`src/domain/indicators.rs`, `src/domain/strategy.rs`):** Constante no usada `DEADBAND_DELTA` (`strategy.rs:16`), `tsmom_multi_horizon` solo en tests (`indicators.rs:163-185`), límite `desired_f64 > i128::MAX as f64` (`strategy.rs:444`), ventanas warmup `505/600` y `127/147`. **0 ediciones por congelamiento matemático absoluto.**
2. **Mantener `floor_to_step` en `SpotPortfolioLedger::apply_buy_fill` (`accounting.rs:421-423`):** Conservado intencionalmente para mantener el ledger en múltiplos exactos operables de `base_precision` sin polvo contable zombi al liquidar, complementado por FIX-1 en reconciliación.
3. **Journal intra-ciclo de órdenes live ante crash entre Orden 1 y Orden 2 (`cycle.rs:209` vs `413`):** El comportamiento actual es estrictamente **fail-closed** (`HALT_LOCK` evita cualquier doble orden). Un journal de órdenes en vuelo o persistencia por orden queda como mejora arquitectónica post-`v1.1.2`.
4. **Recuperación automática de `run.lock` obsoleto tras `SIGKILL`/reboot (`state_store.rs:88-125`):** Evita FFI/`unsafe` (`flock`) o heurísticas específicas de `/proc`; documentado en el Runbook operativo.
5. **Preservación de API pública (`CycleConfig.recv_window_ms`, helpers `pub` en `types.rs`/`accounting.rs`), `quote_precision` dinámico en `OrderRequest`, batching REST, estado absorbente TWR en equity literal `0`, FNV-1a vs SHA-256 en ledger, y reportes históricos `DOCS/PHASE_1..3`:** Fuera de alcance de `v1.1.2`; registrados como notas de arquitectura futura.

---

## Sección 3: Especificación Matemática, Contable y Criptográfica (`v1.1.2`)

### 3.1 Reconciliación Asimétrica de Polvo (`src/application/reconcile.rs`)

Sea $Q_i^{\text{wallet}} = Q_{i,\text{free}} + Q_{i,\text{locked}}$, $Q_i^{\text{ledger}} = \text{positions}[i].\text{qty\_1e8}$, $s_i = \text{rules}[i].\text{base\_precision}$, $m_i = \text{rules}[i].\text{min\_order\_amt}$, $p_i = \text{prices}[i] > 0$ y $d_i = Q_i^{\text{wallet}} - Q_i^{\text{ledger}}$ en escala $10^8$:

1. **Validación previa a toda mutación del ledger:** Se exigen `rules[i].symbol == sym`, $s_i > 0$, $m_i > 0$ y $p_i > 0$ $\forall i \in \{0,\dots,N-1\}$ antes de registrar cualquier `external_deposit` o `external_withdrawal`.
2. **Faltante en billetera ($d_i < 0$, $Q_i^{\text{wallet}} < Q_i^{\text{ledger}}$) — Guarda Estricta:**
   $$(-d_i) > s_i \implies \text{BaseDiscrepancy} \implies \texttt{HALT\_LOCK} + \texttt{RECONCILIATION\_MISMATCH}$$
   Incluso si el nocional faltante es menor que `$5.00` (p. ej. `-0.00002 XAUT` $\approx$ `-$0.072`), el sistema detiene inmediatamente.
3. **Excedente en billetera ($d_i > 0$, $Q_i^{\text{wallet}} > Q_i^{\text{ledger}}$) — Nocional Conservador `ceil`:**
   - Si $0 < d_i \le s_i$: residuo normal de un solo paso; sin alerta ni bloqueo.
   - Si $d_i > s_i$:
     $$N_i^{\text{ceil}} = \left\lfloor \frac{d_i \cdot p_i + (10^8 - 1)}{10^8} \right\rfloor \quad (\text{aritmética chequeada } \texttt{i128})$$
     - $N_i^{\text{ceil}} \ge m_i \implies \text{BaseDiscrepancy} \implies \texttt{HALT\_LOCK} + \texttt{RECONCILIATION\_MISMATCH}$ (p. ej. `0.002 XAUT` @ `$3,680` = `$7.36 >= $5.00`).
     - $N_i^{\text{ceil}} < m_i \implies \text{dust\_notices.push}(\cdot) \implies \texttt{RECONCILIATION\_DUST\_NOTICE}$ no bloqueante en `logs/m2b_audit_ledger.jsonl`, sin mutar el ledger y preservando `Drift == 0` (p. ej. `0.000013 XAUT` @ `$3,600` = `$0.0468 < $5.00`).

### 3.2 Contabilidad Exacta de Moneda de Comisión y Prueba de `Drift == 0` (`accounting.rs` + `cycle.rs`)

Por la identidad de conservación contable del libro (`src/domain/accounting.rs:231-374`):
$$\text{drift\_mtm}(p) \equiv \text{drift\_book} = \Bigl(C + \sum_i B_i\Bigr) - \Bigl(D + R_{\text{gross}} - F_{\text{sell}}\Bigr)$$
donde $C = \text{cash\_1e8}$, $B_i = \text{cost\_basis\_usdt\_1e8}$, $D = \text{total\_deposits\_1e8}$, $R_{\text{gross}} = \text{realized\_pnl\_gross\_1e8}$ y $F_{\text{sell}} = \text{cum\_sell\_fees\_usdt\_1e8}$. En los 4 caminos de `apply_live_fill`:

| Rama (`side`, `fee_in_base`) | Método `SpotPortfolioLedger` | $\Delta C$ | $\Delta Q_i$ | $\Delta B_i$ | $\Delta R_{\text{gross}}$ | $\Delta F_{\text{sell}}$ | $\Delta\text{drift\_mtm}(p)$ |
|---|---|---|---|---|---|---|---|
| `(Buy, true)` (estándar) | `apply_buy_fill` | $-q$ | $+\lfloor(g_b - f_b)/s_i\rfloor s_i$ | $+q$ | $0$ | $0$ | $(-q+q) - 0 = \mathbf{0}$ |
| `(Buy, false)` (fee USDT) | `apply_buy_fill_quote_fee` | $-(q + f_u)$ | $+\lfloor g_b / s_i\rfloor s_i$ | $+(q + f_u)$ | $0$ | $0$ | $(-(q+f_u)+(q+f_u)) - 0 = \mathbf{0}$ |
| `(Sell, false)` (estándar) | `apply_sell_fill` | $+(q - f_u)$ | $-g_b$ | $-B_{\text{rel}}(g_b)$ | $+(q - B_{\text{rel}})$ | $+f_u$ | $(q - f_u - B_{\text{rel}}) - (q - B_{\text{rel}} - f_u) = \mathbf{0}$ |
| `(Sell, true)` (fee base) | `apply_sell_fill_base_fee` | $+q$ | $-(g_b + f_b)$ | $-B_{\text{rel}}(g_b + f_b)$ | $+(q - B_{\text{rel}})$ | $0$ | $(q - B_{\text{rel}}) - (q - B_{\text{rel}}) = \mathbf{0}$ |

- En `(Sell, true)`, $B_{\text{rel}}$ se libera proporcionalmente sobre $q_{\text{tot}} = g_b + f_b$ (y exactamente $B_{\text{rel}} = B_i$ cuando $q_{\text{tot}} = Q_i$), garantizando $B'_i = 0$ en liquidación total y coincidencia exacta de efectivo y moneda base con la billetera real.
- `STATE_SCHEMA_VERSION = 2` y las 11 claves JSON de `PortfolioSnapshot` permanecen 100% inalteradas.

### 3.3 Paridad de Precios `B2-01` vs `A0_4H` (`src/application/cycle.rs`)

- En el mismo `ts_ms`, `B2-01` y `A0_4H` consumen exactamente el mismo slice `&persisted.last_prices_1e8` (proveniente de `fetch_tickers`) para `mark_to_market`, `current_weights`, `plan_rebalance_orders`, `simulate_paper_orders`, `assert_zero_drift`, `equity_1e8` y `last_prices_1e8` (`0.00 bps` de desfase).
- Las señales `compute_a0_4h_signals(&aligned_4h)` continúan calculándose exclusivamente sobre velas `4h` UTC cerradas (`0` look-ahead; probado bit-a-bit mediante `to_bits()` con ticker desplazado `+25 bps`).

### 3.4 Trazabilidad Criptográfica SHA-256 (FIPS 180-4) en Rust `std` Puro (`src/infrastructure/binary_integrity.rs`)

- Implementación propia FIPS 180-4 sin crates externos (`H0[8]`, `K[64]`, lectura streaming por bloques de 64 KiB sobre `std::env::current_exe()`), validada contra vectores NIST (`""` $\to$ `e3b0c442...`, `"abc"` $\to$ `ba7816bf...`, 56 bytes, 112 bytes, `1_000_000` `'a'`, particionado de chunks 1..128 bytes) y contrastada bit a bit contra `Get-FileHash -Algorithm SHA256` sobre el binario release.
- `health` y `status` imprimen las 3 líneas aditivas exactas sin alterar ninguna línea previa:
  - `Binary Version   : 1.1.2`
  - `Binary SHA256    : <64-hex>`
  - `Strategy Params  : B2_01(N_eff=84, LB=72/168/504) | A0_4H(N_eff=21, LB=18/42/126) | DB=8.0% | EXIT=1.5% | W_MAX=40.0% | L_MAX=100.0%`

---

## Sección 4: Evidencia Cruda Sin Editar de las 5 Compuertas Finales

### 4.1 Tabla Resumen de Suites de Pruebas (`80/80` PASS)

| Suite | Base `v1.1.1` | Nuevos `v1.1.2` | Total `v1.1.2` | Resultado |
|---|---:|---:|---:|---|
| `src/lib.rs` (unit tests) | 30 | +11 | **41** | `41 passed; 0 failed` |
| `src/main.rs` (unit tests) | 0 | 0 | **0** | `0 passed; 0 failed` |
| `tests/application_e2e_mocks.rs` | 12 | +5 | **17** | `17 passed; 0 failed` |
| `tests/domain_physics.rs` | 13 | +4 | **17** | `17 passed; 0 failed` |
| `tests/red_team_hygiene.rs` | 5 | 0 (endurecido) | **5** | `5 passed; 0 failed` |
| **TOTAL** | **60** | **+20** | **80** | **`80 passed; 0 failed`** |

### 4.2 Salida Bruta Literal de las 5 Compuertas

```text
=== GATE 1: cargo fmt --all -- --check ===
FMT_EXIT=0
=== GATE 2: cargo clippy --all-targets -- -D warnings ===
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.31s
CLIPPY_EXIT=0
=== GATE 3: cargo test --all-targets ===
    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.29s
     Running unittests src\lib.rs (target\debug\deps\vortex_m2b_spot-1f72e21bda417ca8.exe)

running 41 tests
test application::cycle::tests::defensive_buy_guard_blocks_buys_under_drain_or_halt_and_permits_sells ... ok
test application::cycle::tests::live_spot_double_safety_lock_denies_without_ack ... ok
test application::cycle::tests::live_spot_halt_lock_rejects_cycle_fail_closed ... ok
test application::reconcile::tests::reconcile_allows_sub_min_order_amt_xaut_dust_excess_with_notice_and_zero_drift ... ok
test application::reconcile::tests::reconcile_detects_deposit_and_base_mismatch ... ok
test application::reconcile::tests::reconcile_rejects_tradable_excess_and_any_shortfall_asymmetrically ... ok
test application::reconcile::tests::reconcile_validates_rules_and_prices_before_mutating_ledger ... ok
test domain::accounting::tests::buy_sell_fee_asymmetry_and_zero_drift ... ok
test domain::accounting::tests::hard_drawdown_halt_triggers_above_25_percent ... ok
test domain::accounting::tests::deposit_and_withdrawal_preserve_twr_and_drift ... ok
test domain::accounting::tests::variable_n_1_6_20_zero_drift_and_length_guards ... ok
test domain::indicators::tests::gk_ewma_rejects_invalid_inputs ... ok
test domain::indicators::tests::gk_ewma_respects_floor_and_causal_update ... ok
test domain::indicators::tests::tsmom_multi_horizon_works_and_checks_history ... ok
test domain::strategy::tests::filter_and_aggregate_1h_to_4h_works ... ok
test domain::strategy::tests::plan_rebalance_liquidates_sub_2pct_tradable_and_skips_dust_without_churn ... ok
test domain::strategy::tests::vol_targeted_weights_respect_caps_and_l_max ... ok
test domain::strategy::tests::plan_rebalance_sell_first_anti_dust_and_buy_reserve ... ok
test infrastructure::binary_integrity::tests::format_strategy_params_line_matches_frozen_constants ... ok
test domain::strategy::tests::should_rebalance_liquidates_any_positive_weight_below_target_thresh ... ok
test domain::strategy::tests::signals_b2_01_and_a0_4h_smoke ... ok
test infrastructure::binary_integrity::tests::sha256_streaming_chunks_match_single_shot ... ok
test infrastructure::bybit_spot_v5::tests::execute_spot_order_rejects_sub_cent_buy_before_network ... ok
test infrastructure::bybit_spot_v5::tests::fee_currency_classification_and_resolution_fail_closed ... ok
test infrastructure::bybit_spot_v5::tests::parse_envelope_ret_code_zero_malformed_result_includes_bounded_sanitized_prefix ... ok
test infrastructure::bybit_spot_v5::tests::parse_envelope_returns_exchange_api_error_when_result_is_empty_object ... ok
test application::cycle::tests::paper_cycle_executes_idempotently_and_updates_shadow_4h ... ok
test infrastructure::bybit_spot_v5::tests::retry_idempotent_get_uses_1s_2s_4s_backoff_and_fails_fast_on_non_retryable ... ok
test infrastructure::bybit_spot_v5::tests::parse_wallet_balance_ignores_unrelated_negative_coins_and_normalizes_case ... ok
test infrastructure::bybit_spot_v5::tests::parse_envelope_succeeds_on_ret_code_zero_and_valid_result ... ok
test infrastructure::bybit_spot_v5::tests::parse_wallet_balance_extracts_xaut_for_default_universe ... ok
test infrastructure::bybit_spot_v5::tests::test_paper_noop_execution_port_errors ... ok
test infrastructure::bybit_spot_v5::tests::retryable_error_classifier_covers_transient_codes_and_rejects_fatal_errors ... ok
test infrastructure::bybit_spot_v5::tests::test_sign_bybit_v5_deterministic ... ok
test infrastructure::config::tests::test_universe_env_parsing_and_fail_closed_validation ... ok
test infrastructure::config::tests::test_dotenv_parser_and_token_fallback ... ok
test infrastructure::telegram::tests::redact_and_sanitize_hides_bot_token_strips_controls_and_caps_length ... ok
test infrastructure::state_store::tests::test_audit_seal_and_verify ... ok
test infrastructure::state_store::tests::test_schema_v2_fail_closed_rejects_v1_mismatch_and_corrupt_len ... ok
test infrastructure::binary_integrity::tests::sha256_matches_fips_180_4_vectors ... ok
test infrastructure::binary_integrity::tests::sha256_file_and_current_exe_work ... ok

test result: ok. 41 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.89s

     Running unittests src\main.rs (target\debug\deps\vortex_m2b_spot-0aa0086c0e3e0f80.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\application_e2e_mocks.rs (target\debug\deps\application_e2e_mocks-36aadd2de898252b.exe)

running 17 tests
test bybit_v5_hmac_sha256_known_test_vectors ... ok
test config_env_universe_parsing_defaults_and_fail_closed ... ok
test hot_load_v111_schema_v2_state_preserves_exact_json_keys_and_zero_drift ... ok
test live_spot_double_safety_lock_and_lockfile_rejections ... ok
test fs_state_store_atomic_persistence_audit_seal_and_run_lock_contention ... ok
test e2e_six_pair_universe_with_xaut_4h_boundary_live_reconciliation_and_order_link_id ... ok
test drain_mode_in_paper_blocks_new_buys_and_allows_exit_sells ... ok
test multi_hour_crossing_4h_utc_boundary_and_idempotency ... ok
test live_spot_apply_live_fill_nonstandard_fee_currencies_zero_drift_and_clean_reconcile ... ok
test drain_mode_in_live_spot_blocks_new_buys_and_executes_exit_sells ... ok
test hot_load_v110_schema_v2_state_runs_1h_and_4h_and_liquidates_sub_2pct_positions ... ok
test telegram_notifier_failure_does_not_abort_cycle_or_persistence ... ok
test state_store_schema_v2_fail_closed_rejects_v1_universe_mismatch_order_and_corrupt_lengths ... ok
test live_spot_three_xaut_buys_sub_min_order_amt_dust_no_halt_and_asymmetric_guards ... ok
test shadow_4h_uses_exact_live_ticker_parity_with_primary_while_signals_stay_closed_4h ... ok
test persisted_mode_mismatch_fails_closed_and_hard_drawdown_halt_fires_once ... ok
test bybit_v5_v102_regression_transient_get_retries_and_retcode_before_result ... ok

test result: ok. 17 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.01s

     Running tests\domain_physics.rs (target\debug\deps\domain_physics-043c928f85a346d1.exe)

running 17 tests
test garman_klass_ewma_closed_form_floor_nan_and_annualization ... ok
test buy_with_usdt_quote_fee_exact_accounting_and_zero_drift ... ok
test buy_fill_rejects_zero_net_qty_without_zombie_cost_basis ... ok
test anti_dust_escalation_and_below_5_usdt_buy_skipped ... ok
test external_deposit_plus_50_usdt_is_neutral_to_twr_and_trading_pnl ... ok
test hard_drawdown_halt_strictly_above_25_percent ... ok
test cash_constrained_buy_1_15_pct_then_zero_target_liquidates_fully_zero_drift ... ok
test parse_decimal_1e8_and_price_from_f64_adversarial_boundaries ... ok
test sell_with_base_fee_partial_and_full_liquidation_zero_drift ... ok
test post_trim_two_hour_sequence_9_6_to_1_6_to_0_liquidates_fully_zero_drift ... ok
test spot_v5_asymmetric_fee_accounting_and_zero_drift ... ok
test strict_sell_first_buy_second_with_zero_initial_cash_and_reserve ... ok
test sub_minimum_dust_0_06_usdt_zero_churn_across_consecutive_cycles_zero_drift ... ok
test xaut_low_volatility_regime_floor_wmax_and_lmax_rescaling_closed_form ... ok
test tsmom_1h_72_168_504_closed_form_and_1h_to_4h_aggregator ... ok
test universe_validation_fail_closed_and_variable_n_accounting ... ok
test zero_lookahead_b2_01_bit_identical_after_future_perturbation ... ok

test result: ok. 17 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

     Running tests\red_team_hygiene.rs (target\debug\deps\red_team_hygiene-c7528d764c76a69e.exe)

running 5 tests
test v112_release_metadata_and_regression_guards ... ok
test src_has_zero_panic_unwrap_expect_todo_unimplemented_or_unsafe ... ok
test domain_has_zero_external_crate_imports ... ok
test gitignore_env_example_and_secret_hygiene ... ok
test governed_files_are_utf8_no_bom_pure_lf_and_zero_banned_strings ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s

TEST_EXIT=0
=== GATE 4: cargo build --release + version + SHA256 cross-check ===
    Finished `release` profile [optimized] target(s) in 34.74s
RELEASE_EXIT=0
VERSION_OUT=vortex-m2b-spot 1.1.2
PS_SHA256=04c323d0e5f5cc421984912f6acebf35ec93c4d9be03b4834ab405156231216b
=== VORTEX-M2B-SPOT STATUS ===
Binary Version   : 1.1.2
Binary SHA256    : 04c323d0e5f5cc421984912f6acebf35ec93c4d9be03b4834ab405156231216b
Strategy Params  : B2_01(N_eff=84, LB=72/168/504) | A0_4H(N_eff=21, LB=18/42/126) | DB=8.0% | EXIT=1.5% | W_MAX=40.0% | L_MAX=100.0%
State dir        : C:\Users\fergu\AppData\Local\Temp\vortex_v112_status_check_12708\state
Logs dir         : C:\Users\fergu\AppData\Local\Temp\vortex_v112_status_check_12708\logs
Universe (6)     : BTCUSDT,ETHUSDT,SOLUSDT,LINKUSDT,AVAXUSDT,XAUTUSDT
DRAIN_MODE.lock  : false
HALT_LOCK        : false
Primary B2-01    : not initialized yet (no primary_state.json)
=== GATE 5: Encoding Audit (0 BOM, 0 CRLF) + Frozen Files Diff ===
GOVERNED_FILES=36 BOM_COUNT=0 CR_COUNT=0
FROZEN_DIFF_LINES=0
MAIN_SHORT=c290de0
```

---

## Sección 5: Criterios de Entrada Pendientes Antes de Promover a `--live-spot` en Tokio

Antes de fusionar `fix/v1.1.2-prelive-hardening-and-audit`, desplegar en Tokio y promover desde `--paper` hacia `--live-spot`, verificar los siguientes criterios operacionales:

1. **Revisión y merge controlado por el operador:** Revisar el commit local en `fix/v1.1.2-prelive-hardening-and-audit`, fusionar a `main` y hacer `git push` solo bajo aprobación explícita (esta sesión mantuvo `main` intacto en `c290de0` y `0` pushes).
2. **Validación en caliente `--paper` en Tokio (`v1.1.2`):** Actualizar el binario en Tokio en modo `--paper` (sin reiniciar `state/`), confirmar `Binary Version: 1.1.2`, coincidencia exacta de `Binary SHA256` con `sha256sum`, `Strategy Params` congelados, continuidad horaria `100%`, `0.00 bps` de desfase entre `B2-01` y `A0_4H` en cierres `4h` UTC, y `drift_1e8 == 0` en todo `m2b_audit_ledger.jsonl`.
3. **Aislamiento de subcuenta Bybit `UNIFIED`:**
   - Subcuenta dedicada exclusiva para `VORTEX-M2B-SPOT` sin órdenes límite manuales abiertas (`locked == 0`), sin préstamos/margen activo y con **descuento de comisiones en `MNT` DESACTIVADO** (para garantizar comisiones estrictamente en `base_coin` o `USDT`).
   - API Key Spot V5 con permisos estrictos de **Spot Trade** (sin permisos de retiro), IP whitelisted al host Tokio y `.env` con permisos `0600`.
4. **Archivo explícito del estado `--paper` antes del switch de modo:** Gracias a la guarda `AUD-P1-1` (`prev_state.mode != cfg.mode`), al promover a `--live-spot` el operador debe respaldar/archivar `state/primary_state.json` de `--paper` para que `--live-spot` arranque limpiamente desde `/v5/account/wallet-balance` (Double Safety Lock: `BYBIT_SPOT_LIVE_EXECUTION=true` y `BYBIT_SPOT_ACK_LIVE=YES_I_ACCEPT_0X_SPOT_RISK`).
5. **Canario controlado con capital acotado:** Ejecutar ventana inicial de observación en `--live-spot` verificando el primer ciclo con compras múltiples (validando que cualquier polvo acumulado sub-`$5.00` emita únicamente `RECONCILIATION_DUST_NOTICE` sin `HALT_LOCK`) y confirmando alertas Telegram limpias y sin exposición de secretos.
