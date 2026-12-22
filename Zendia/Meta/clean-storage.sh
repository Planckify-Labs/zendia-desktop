#!/usr/bin/env bash
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

exec python3 "$(dirname "${BASH_SOURCE[0]}")/clean_storage.py" "$@"
