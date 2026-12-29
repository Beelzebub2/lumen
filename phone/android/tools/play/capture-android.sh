#!/usr/bin/env bash
# Optional capture only; never publish raw output or enable shell tracing here.
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
exec "${PDS_CAPTURE_PYTHON:-python3}" "$(dirname -- "${BASH_SOURCE[0]}")/capture-android.py" >/dev/null 2>&1
