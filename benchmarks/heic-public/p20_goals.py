# SPDX-License-Identifier: LGPL-3.0-or-later
"""Shared P20 scoring rules. Keep independent of either benchmark runner."""

TRIALS = 12


def require(condition, key):
    if not condition:
        raise ValueError(key)


def goals(base_self, own, ref_peak, peak):
    """End-to-end elapsed time is reported separately and cannot veto a pass."""
    require(min(base_self, own, ref_peak, peak) > 0, "non-positive score")
    return base_self >= 2 * own, 10 * peak <= 7 * ref_peak
