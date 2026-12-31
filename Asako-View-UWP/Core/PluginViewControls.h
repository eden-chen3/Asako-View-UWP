#pragma once

// Per-plugin-tab state for the 1.12.0 extension view-controls protocol.
// A page opts in by sending `view_bars`; until then (and after it sends a
// non-collapsed state) the host title bar keeps its normal behavior. The
// state lives for the current mount only and is deliberately not persisted.

namespace asako
{
    struct PluginViewControls
    {
        bool barsControlled = false;
        bool barsCollapsed = false;

        // Returns true when the effective collapsed state changed. Sending the
        // same target value is a valid idempotent sync and still marks the page
        // as opted in.
        bool ApplyBarsMessage(bool collapsed)
        {
            barsControlled = true;
            if (barsCollapsed == collapsed) return false;
            barsCollapsed = collapsed;
            return true;
        }

        // Reserved for a host-side bars toggle; only pages that opted in are
        // allowed to change this mount's toolbar state.
        bool ToggleBars()
        {
            if (!barsControlled) return false;
            barsCollapsed = !barsCollapsed;
            return true;
        }

        bool BarsCollapsed() const { return barsControlled && barsCollapsed; }
        bool BarsControlled() const { return barsControlled; }
        bool TitleBarHidden(bool fullscreen) const { return fullscreen || BarsCollapsed(); }
    };
}
