#!/usr/bin/env bash
set -euo pipefail

FORCE_VSPOT=0
FORCE_SERVICE=0

usage() {
    cat <<'EOF'
Usage: install_tokio.sh [--force-vspot] [--force-service] [-h|--help]

Options:
  --force-vspot     Overwrite existing /usr/local/bin/vspot with repo deploy/vspot
  --force-service   Overwrite existing systemd service unit even if it contains --live-spot
  -h, --help        Show this help message and exit
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --force-vspot)
            FORCE_VSPOT=1
            shift
            ;;
        --force-service)
            FORCE_SERVICE=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "ERROR: unknown argument '$1'" >&2
            usage >&2
            exit 1
            ;;
    esac
done

service_has_live_spot() {
    local service_file="$1"
    if [[ -r "${service_file}" ]]; then
        grep -Fq -- '--live-spot' "${service_file}"
    else
        sudo grep -Fq -- '--live-spot' "${service_file}"
    fi
}

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
TARGET_DIR="/home/ubuntu/vortex-m2b-spot"
BIN_DIR="${TARGET_DIR}/bin"
STATE_DIR="${TARGET_DIR}/state"
LOGS_DIR="${TARGET_DIR}/logs"
SYSTEMD_DIR="/etc/systemd/system"
VSPOT_BIN="/usr/local/bin/vspot"
SERVICE_FILE="${SYSTEMD_DIR}/vortex-m2b-spot.service"
TIMER_FILE="${SYSTEMD_DIR}/vortex-m2b-spot.timer"

echo "[1/6] Preparing target directories at ${TARGET_DIR}..."
mkdir -p "${BIN_DIR}" "${STATE_DIR}" "${LOGS_DIR}"

if [[ ! -f "${TARGET_DIR}/.env" && -f "${REPO_DIR}/.env.example" ]]; then
    echo "[2/6] Initializing ${TARGET_DIR}/.env from .env.example (paper defaults)..."
    install -m 0600 "${REPO_DIR}/.env.example" "${TARGET_DIR}/.env"
else
    echo "[2/6] Preserving existing ${TARGET_DIR}/.env..."
fi

for state_file in "${STATE_DIR}/primary_state.json" "${STATE_DIR}/m2b_shadow_4h_state.json"; do
    if [[ -f "${state_file}" ]] && grep -Eq '"schema_version"[[:space:]]*:[[:space:]]*1([^0-9]|$)' "${state_file}"; then
        echo "WARNING: ${state_file} uses schema_version=1 (v1.0.x)."
        echo "         v1.1+ enforces fail-closed schema_version=2; back up and archive v1 state files before starting the v1.1+ timer."
    fi
done

echo "[3/6] Building release binary with low CPU/IO priority..."
cd "${REPO_DIR}"
nice -n 19 ionice -c 3 cargo build --release

RELEASE_BIN="${REPO_DIR}/target/release/vortex-m2b-spot"
if [[ ! -x "${RELEASE_BIN}" ]]; then
    echo "ERROR: release binary missing at ${RELEASE_BIN}" >&2
    exit 1
fi

echo "[4/6] Installing binary atomically to ${BIN_DIR}/vortex-m2b-spot..."
TMP_BIN="${BIN_DIR}/vortex-m2b-spot.tmp.$$"
install -m 0755 "${RELEASE_BIN}" "${TMP_BIN}"
mv -f "${TMP_BIN}" "${BIN_DIR}/vortex-m2b-spot"

if [[ -e "${VSPOT_BIN}" && "${FORCE_VSPOT}" -eq 0 ]]; then
    echo "[5/6] Preserving existing ${VSPOT_BIN} (pass --force-vspot to overwrite with repo deploy/vspot)..."
else
    echo "[5/6] Installing read-only helper ${VSPOT_BIN}..."
    sudo install -m 0755 "${REPO_DIR}/deploy/vspot" "${VSPOT_BIN}"
fi

if [[ -f "${SERVICE_FILE}" && "${FORCE_SERVICE}" -eq 0 ]] && service_has_live_spot "${SERVICE_FILE}"; then
    echo "[6/6] WARNING: Preserving existing live service unit ${SERVICE_FILE} (contains --live-spot; pass --force-service to overwrite with --paper)..."
else
    echo "[6/6] Installing systemd service ${SERVICE_FILE} (--paper mode)..."
    sudo install -m 0644 "${REPO_DIR}/deploy/vortex-m2b-spot.service" "${SERVICE_FILE}"
fi
echo "[6/6] Installing systemd timer ${TIMER_FILE} and enabling timer..."
sudo install -m 0644 "${REPO_DIR}/deploy/vortex-m2b-spot.timer" "${TIMER_FILE}"
sudo systemctl daemon-reload
sudo systemctl enable --now vortex-m2b-spot.timer

echo "Done. Verify with: vspot health && vspot timer"
