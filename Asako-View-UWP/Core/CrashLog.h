#pragma once

#include <chrono>
#include <filesystem>
#include <fstream>
#include <string>
#include <string_view>
#include <windows.h>

namespace asako
{
    // Appends one fixed-summary line to a crash log. Callers must pass a
    // redacted summary, never raw exception messages or document content.
    inline void AppendCrashLogLine(std::wstring const& path, std::string_view summary)
    {
        try
        {
            if (path.empty() || summary.empty()) return;
            std::ofstream log(std::filesystem::path(path), std::ios::app | std::ios::binary);
            if (!log) return;
            const auto now = std::chrono::duration_cast<std::chrono::milliseconds>(
                std::chrono::system_clock::now().time_since_epoch()).count();
            log << now << " UTC-ms " << GetCurrentThreadId() << ' ';
            for (char ch : summary)
            {
                log << ((ch == '\r' || ch == '\n') ? ' ' : ch);
            }
            log << '\n';
            log.flush();
        }
        catch (...) {}
    }
}
