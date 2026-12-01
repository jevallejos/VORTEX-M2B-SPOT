# VORTEX-M2B-SPOT — Índice de Documentación

Documentación técnica y operacional de **VORTEX-M2B-SPOT** (`v1.1.2`, `schema_version = 2`): motor determinístico `1h` Spot `0x` TSMOM Vol-Targeted (`B2-01`) con libro sombra paralelo `4h` UTC (`A0_4H`) para Bybit Spot V5 (`UNIFIED`, `LONG_FLAT`) y universo Spot `*USDT` configurable (por defecto `6` pares: `BTCUSDT`, `ETHUSDT`, `SOLUSDT`, `LINKUSDT`, `AVAXUSDT`, `XAUTUSDT`).

---

## Documentos Principales

| Documento | Propósito |
|---|---|
| [`README.md`](../README.md) | Resumen ejecutivo `v1.1.2`, `M2B_UNIVERSE_SYMBOLS`, parámetros congelados (`B2-01` / `A0_4H`), reconciliación asimétrica de polvo, consistencia de moneda de comisión, trazabilidad SHA-256 pura en `std`, contrato `schema_version = 2` y comandos CLI (`run --paper`, `run --live-spot`, `status`, `health`). |
| [`DOCS/PHASE_4_V112_PRELIVE_HARDENING_REPORT.md`](PHASE_4_V112_PRELIVE_HARDENING_REPORT.md) | Reporte forense de Fase 4 (`v1.1.2`): inventario completo de auditoría e higiene, reconciliación asimétrica sub-`min_order_amt` (`dust_notices`), contabilidad exacta de moneda de comisión (`Buy` en USDT / `Sell` en base + rechazo Fail-Closed de 3.ª moneda), paridad de precios vivos `B2-01` vs `A0_4H`, SHA-256 FIPS 180-4 en `std` puro + parámetros compilados, compatibilidad en caliente `v1.1.0/v1.1.1 -> v1.1.2`, evidencia verbatim (`80/80` pruebas) y criterios pre-live. |
| [`DOCS/PHASE_3_V111_LIQUIDATION_SLIT_FIX_REPORT.md`](PHASE_3_V111_LIQUIDATION_SLIT_FIX_REPORT.md) | Reporte forense histórico de Fase 3 (`v1.1.1`): eliminación de la rendija de liquidación (`LIQUIDATE_CURRENT_THRESH = 0.02`), análisis matemático antes/después sobre `$1,060.00`, prueba E2E de compatibilidad en caliente `v1.1.0 -> v1.1.1` y evidencia verbatim (`60/60` pruebas). |
| [`DOCS/PHASE_2_V110_DYNAMIC_UNIVERSE_XAUT_REPORT.md`](PHASE_2_V110_DYNAMIC_UNIVERSE_XAUT_REPORT.md) | Reporte forense histórico de Fase 2 (`v1.1.0`): inventario de universo dinámico `*USDT`, prueba de invariancia matemática ($\sigma_{\text{target}} / 4 = 0.125$ fijo), análisis `XAUTUSDT` bajo piso `0.15`, contrato Fail-Closed `schema_version = 2` y evidencia verbatim (`54/54` pruebas). |
| [`DOCS/PHASE_1_ARCHITECTURE_AND_VERIFICATION_REPORT.md`](PHASE_1_ARCHITECTURE_AND_VERIFICATION_REPORT.md) | Reporte forense histórico de Fase 1 (`v1.0.0`): arquitectura Hexagonal Clean DDD, ecuaciones base y línea base inicial. |
| [`DOCS/RUNBOOK_TOKIO_PAPER.md`](RUNBOOK_TOKIO_PAPER.md) | Runbook operacional paso a paso (`v1.1.2`) para despliegue `--paper` en `/home/ubuntu/vortex-m2b-spot` (Tokio VPS), configuración de `M2B_UNIVERSE_SYMBOLS`, actualización en caliente `v1.1.0/v1.1.1 -> v1.1.2` (`schema_version = 2` intacto), migración respaldada heredada `v1.0.x -> v1.1.x` (`schema_version = 1 -> 2`), monitoreo vía `vspot`, trazabilidad `Binary SHA256` y procedimientos `DRAIN_MODE.lock` / `HALT_LOCK`. |

---

## Artefactos Clave de Despliegue, Configuración y CI

| Archivo | Descripción |
|---|---|
| [`Cargo.toml`](../Cargo.toml) | Manifiesto Rust `v1.1.2` (`edition = 2021`, `rust-version = 1.74`), lints estrictos (`unsafe_code = "forbid"`, `dead_code = "deny"`, `unwrap_used/expect_used/panic/todo/unimplemented = "deny"`) y perfil `release` (`lto = "fat"`, `panic = "abort"`). |
| [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) | Pipeline CI (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --all-targets`, `cargo build --release`). |
| [`.env.example`](../.env.example) | Plantilla de variables de entorno con valores seguros por defecto para `--paper`, `M2B_UNIVERSE_SYMBOLS` (6 pares con `XAUTUSDT`) y placeholders vacíos de credenciales. |
| [`.gitattributes`](../.gitattributes) | Reglas de fin de línea `eol=lf` para código Rust, TOML, Markdown, YAML, scripts shell y `deploy/vspot`. |
| [`deploy/install_tokio.sh`](../deploy/install_tokio.sh) | Instalador idempotente para `/home/ubuntu/vortex-m2b-spot` (`bin/`, `state/`, `logs/`, `.env` `0600`, aviso si detecta `schema_version=1` en `primary`/`shadow`, preservación por defecto de `/usr/local/bin/vspot` y de servicio `--live-spot` salvo `--force-vspot`/`--force-service`, unidades `systemd`). |
| [`deploy/vortex-m2b-spot.service`](../deploy/vortex-m2b-spot.service) | Servicio `systemd` `Type=oneshot` ejecutando `vortex-m2b-spot run --paper`. |
| [`deploy/vortex-m2b-spot.timer`](../deploy/vortex-m2b-spot.timer) | Temporizador `systemd` horario (`*:00:15 UTC`, `RandomizedDelaySec=10`, `Persistent=true`). |
| [`deploy/vspot`](../deploy/vspot) | CLI operacional de solo lectura (`/usr/local/bin/vspot`: `status`, `logs`, `ledger`, `health`, `timer`). |

---

## Suites de Verificación (`80/80` pruebas)

| Suite | Alcance |
|---|---|
| [`src/lib.rs`](../src/lib.rs) (pruebas unitarias internas) | Módulos `domain` (`accounting`, `indicators`, `strategy`), `application` (`cycle`, `reconcile` incluyendo reconciliación asimétrica de polvo `XAUTUSDT`, frontera `ceil` y validación pre-mutación) e `infrastructure` (`binary_integrity` con vectores NIST FIPS 180-4 SHA-256 y constantes compiladas, `bybit_spot_v5` con validación Fail-Closed de `feeCurrency` y filtro de wallet `UNIFIED`, `config`, `state_store`, `telegram` con redacción de token) (`41` tests). |
| [`tests/domain_physics.rs`](../tests/domain_physics.rs) | Ecuaciones cerradas GK-EWMA, TSMOM multi-horizonte, agregador `1h -> 4h`, invariante zero-lookahead bit-idéntico (6 pares), régimen baja volatilidad `XAUTUSDT`, validación Fail-Closed de universo (`1..=20`), contabilidad `Drift == 0` para `N=1,6,20`, asimetría Spot V5, compra con fee en USDT (`apply_buy_fill_quote_fee`), venta con fee en base (`apply_sell_fill_base_fee`), rechazo de `net_qty == 0` sin base de costo zombi, casos borde adversariales de `parse_decimal_1e8`/`Price1e8::from_f64_checked`, neutralidad TWR (`+$50`), anti-dust, `SELL_FIRST_BUY_SECOND`, hard DD `> 25%` y secuencias `$1,060.00` de liquidación sub-`2.0%` (`17` tests). |
| [`tests/application_e2e_mocks.rs`](../tests/application_e2e_mocks.rs) | Ciclo horario E2E `6` pares con mocks deterministas, cruce `4h` UTC, 3 compras `XAUTUSDT` con polvo acumulado sub-`min_order_amt` (`RECONCILIATION_DUST_NOTICE` sin `HALT_LOCK`, `Drift == 0`) + asimetría excedente tradable/faltante, `apply_live_fill` en monedas de comisión no estándar con conciliación limpia, paridad `0.00 bps` de ticker vivo `B2-01` vs `A0_4H` con señales estrictas sobre velas `4h` cerradas, carga en caliente `v1.1.0`/`v1.1.1 -> v1.1.2` (`schema_version = 2`), guarda Fail-Closed de cambio de modo (`paper <-> live-spot`), deduplicación de `HARD_DRAWDOWN_HALT`, regresión `v1.0.2` HTTP loopback real, `DRAIN_MODE.lock`, Double Safety Lock `--live-spot`, Telegram y `M2B_UNIVERSE_SYMBOLS` (`17` tests). |
| [`tests/red_team_hygiene.rs`](../tests/red_team_hygiene.rs) | Auditoría automática: cero `unsafe`/`unwrap`/`expect`/`panic`/`todo`/`unimplemented` en `src/`, cero crates externos en `src/domain/` y en `src/infrastructure/binary_integrity.rs`, UTF-8 sin BOM + LF puro en todo archivo gobernado, higiene de `.gitignore`/`.env.example`/secretos, metadatos `v1.1.2` (`rust-version = "1.74"`, conjunto exacto de 6 crates), preservación de constantes matemáticas congeladas en `indicators.rs`/`strategy.rs`, `try_exists()` en `state_store.rs` y guardas históricas `51ea185`/`fbfdb38`/`e20cabd`/`c290de0` (`5` tests). |
