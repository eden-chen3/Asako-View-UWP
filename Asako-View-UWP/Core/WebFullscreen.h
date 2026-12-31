#pragma once

#include <cstdint>

namespace asako
{
    // Tracks which plugin tab currently owns the window's DOM-fullscreen state.
    // Tab IDs start at 1, so 0 is the "no fullscreen owner" sentinel. Only one
    // plugin view may take over the window at a time; enter/exit requests for
    // any other tab are ignored so a stale event cannot steal or clear it.
    struct WebFullscreenOwner
    {
        uint64_t owner = 0;

        bool Enter(uint64_t tabId)
        {
            if (tabId == 0 || owner != 0) return false;
            owner = tabId;
            return true;
        }

        bool Exit(uint64_t tabId = 0)
        {
            if (owner == 0) return false;
            if (tabId != 0 && tabId != owner) return false;
            owner = 0;
            return true;
        }

        bool Active() const { return owner != 0; }
        bool Owns(uint64_t tabId) const { return owner != 0 && owner == tabId; }
        uint64_t Owner() const { return owner; }
    };
}
