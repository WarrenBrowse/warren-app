#!/usr/bin/env bash

# Generates the PNG/ICO menubar icons of every platform, in the prod and beta
# trees. Please see /menubar-icons/README.md for more information.

set -eu

if ! command -v python3 > /dev/null; then
    echo >&2 "python3 is required to run this script"
    exit 1
fi

if ! python3 -c 'import numpy' 2> /dev/null; then
    echo >&2 "numpy is required to run this script (python3 -m pip install numpy)"
    exit 1
fi

SCRIPT_DIR="$( cd "$( dirname "${BASH_SOURCE[0]}" )" && pwd )"

# The frames are drawn pixel by pixel at each size they ship in, never scaled
# from a vector rendering: see the docstring of that script for why.
python3 "$SCRIPT_DIR/menubar-icon-frames.py"
