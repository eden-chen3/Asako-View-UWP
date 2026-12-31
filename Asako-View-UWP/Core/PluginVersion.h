#pragma once

// Plugin version comparison ported from Asako View 1.12.0's market upgrade
// rules: trim, accept a leading v/V, fill 1 and 1.2 to three numeric parts, and
// compare SemVer precedence including prerelease identifiers (build metadata is
// ignored). Locally installed versions and market versions are compared this
// way; arbitrary non-version text is never treated as "newer".

#include <algorithm>
#include <cstdint>
#include <cwctype>
#include <limits>
#include <string>
#include <utility>
#include <vector>

namespace asako
{
    enum class PluginVersionRelation
    {
        Unknown,
        CandidateOlder,
        Same,
        CandidateNewer,
    };

    namespace plugin_version_detail
    {
        struct ParsedVersion
        {
            uint64_t major = 0;
            uint64_t minor = 0;
            uint64_t patch = 0;
            std::vector<std::wstring> prerelease;
        };

        inline bool IsDigits(std::wstring const& text)
        {
            if (text.empty()) return false;
            for (wchar_t ch : text)
            {
                if (ch < L'0' || ch > L'9') return false;
            }
            return true;
        }

        inline bool ParseNumber(std::wstring const& text, uint64_t& value)
        {
            if (!IsDigits(text)) return false;
            if (text.size() > 1 && text.front() == L'0') return false;
            uint64_t result = 0;
            for (wchar_t ch : text)
            {
                const uint64_t digit = static_cast<uint64_t>(ch - L'0');
                if (result > (std::numeric_limits<uint64_t>::max() - digit) / 10) return false;
                result = result * 10 + digit;
            }
            value = result;
            return true;
        }

        inline bool ValidIdentifier(std::wstring const& text)
        {
            if (text.empty()) return false;
            for (wchar_t ch : text)
            {
                const bool allowed = (ch >= L'0' && ch <= L'9') ||
                    (ch >= L'A' && ch <= L'Z') ||
                    (ch >= L'a' && ch <= L'z') || ch == L'-';
                if (!allowed) return false;
            }
            return true;
        }

        inline bool ParseVersion(std::wstring input, ParsedVersion& out)
        {
            while (!input.empty() && std::iswspace(static_cast<wint_t>(input.back())) != 0) input.pop_back();
            size_t start = 0;
            while (start < input.size() && std::iswspace(static_cast<wint_t>(input[start])) != 0) ++start;
            input.erase(0, start);
            if (!input.empty() && (input.front() == L'v' || input.front() == L'V')) input.erase(0, 1);
            if (input.empty()) return false;

            // Build metadata never participates in precedence.
            if (const size_t plus = input.find(L'+'); plus != std::wstring::npos)
            {
                input.resize(plus);
            }
            if (input.empty()) return false;

            std::wstring base = input;
            std::wstring prerelease;
            const size_t dash = input.find(L'-');
            if (dash != std::wstring::npos)
            {
                base = input.substr(0, dash);
                prerelease = input.substr(dash + 1);
            }
            const size_t dots = static_cast<size_t>(std::count(base.begin(), base.end(), L'.'));
            if (dots == 0) base += L".0.0";
            else if (dots == 1) base += L".0";

            std::vector<std::wstring> parts;
            size_t position = 0;
            while (true)
            {
                const size_t next = base.find(L'.', position);
                parts.push_back(base.substr(position, next == std::wstring::npos ? std::wstring::npos : next - position));
                if (next == std::wstring::npos) break;
                position = next + 1;
            }
            if (parts.size() != 3) return false;
            ParsedVersion parsed;
            if (!ParseNumber(parts[0], parsed.major) ||
                !ParseNumber(parts[1], parsed.minor) ||
                !ParseNumber(parts[2], parsed.patch))
            {
                return false;
            }

            if (dash != std::wstring::npos)
            {
                if (prerelease.empty()) return false;
                size_t preStart = 0;
                while (true)
                {
                    const size_t next = prerelease.find(L'.', preStart);
                    const std::wstring token = prerelease.substr(
                        preStart, next == std::wstring::npos ? std::wstring::npos : next - preStart);
                    if (!ValidIdentifier(token)) return false;
                    if (IsDigits(token) && token.size() > 1 && token.front() == L'0') return false;
                    parsed.prerelease.push_back(token);
                    if (next == std::wstring::npos) break;
                    preStart = next + 1;
                }
            }
            out = std::move(parsed);
            return true;
        }

        inline int ComparePrerelease(ParsedVersion const& a, ParsedVersion const& b)
        {
            if (a.prerelease.empty() && b.prerelease.empty()) return 0;
            if (a.prerelease.empty()) return 1;
            if (b.prerelease.empty()) return -1;
            const size_t count = (std::min)(a.prerelease.size(), b.prerelease.size());
            for (size_t i = 0; i < count; ++i)
            {
                const auto& left = a.prerelease[i];
                const auto& right = b.prerelease[i];
                const bool leftNumeric = IsDigits(left);
                const bool rightNumeric = IsDigits(right);
                if (leftNumeric && rightNumeric)
                {
                    if (left.size() != right.size()) return left.size() < right.size() ? -1 : 1;
                    if (left != right) return left < right ? -1 : 1;
                }
                else if (leftNumeric != rightNumeric)
                {
                    return leftNumeric ? -1 : 1;
                }
                else if (left != right)
                {
                    return left < right ? -1 : 1;
                }
            }
            if (a.prerelease.size() == b.prerelease.size()) return 0;
            return a.prerelease.size() < b.prerelease.size() ? -1 : 1;
        }
    }

    // Compares the installed `current` version against the market `candidate`.
    // CandidateNewer means the update button should be offered.
    inline PluginVersionRelation ComparePluginVersions(std::wstring current, std::wstring candidate)
    {
        if (current == candidate) return PluginVersionRelation::Same;
        plugin_version_detail::ParsedVersion installed;
        plugin_version_detail::ParsedVersion available;
        if (!plugin_version_detail::ParseVersion(std::move(current), installed) ||
            !plugin_version_detail::ParseVersion(std::move(candidate), available))
        {
            return PluginVersionRelation::Unknown;
        }
        int order = 0;
        if (installed.major != available.major) order = installed.major < available.major ? 1 : -1;
        else if (installed.minor != available.minor) order = installed.minor < available.minor ? 1 : -1;
        else if (installed.patch != available.patch) order = installed.patch < available.patch ? 1 : -1;
        else order = plugin_version_detail::ComparePrerelease(available, installed);
        if (order > 0) return PluginVersionRelation::CandidateNewer;
        if (order < 0) return PluginVersionRelation::CandidateOlder;
        return PluginVersionRelation::Same;
    }

    inline bool IsNewerPluginVersion(std::wstring current, std::wstring candidate)
    {
        return ComparePluginVersions(std::move(current), std::move(candidate)) ==
            PluginVersionRelation::CandidateNewer;
    }
}
