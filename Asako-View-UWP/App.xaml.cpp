#include "pch.h"
#include "App.xaml.h"
#include "MainPage.xaml.h"
#include "Core/AppPreferences.h"
#include "Core/CrashLog.h"
#include "Core/RustFfi.h"

using namespace winrt;
using namespace Windows::ApplicationModel;
using namespace Windows::ApplicationModel::Activation;
using namespace Windows::Foundation;
using namespace Windows::Foundation;
using namespace Windows::Storage;
using namespace Windows::UI::Xaml;
using namespace Windows::UI::Xaml::Controls;
using namespace Windows::UI::Xaml::Navigation;
using namespace Windows::UI::ViewManagement;
using namespace Asako_View_UWP;
using namespace Asako_View_UWP::implementation;

namespace
{
    void ApplyRememberedLaunchWindowSize()
    {
        if (!asako::AppPreferences::RememberWindowSize()) return;
        const auto size = asako::AppPreferences::SavedWindowSize();
        if (size.first <= 0.0 || size.second <= 0.0) return;
        try
        {
            ApplicationView::PreferredLaunchWindowingMode(ApplicationViewWindowingMode::PreferredLaunchViewSize);
            ApplicationView::PreferredLaunchViewSize(winrt::Windows::Foundation::Size{
                static_cast<float>(size.first), static_cast<float>(size.second) });
        }
        catch (...) {}
    }

    std::wstring LocalCrashLogPath()
    {
        try
        {
            auto folder = Windows::Storage::ApplicationData::Current().LocalFolder();
            std::wstring root(folder.Path().c_str());
            if (root.empty()) return {};
            return root + L"\\crash.log";
        }
        catch (...) { return {}; }
    }

    void AppendUnhandledCrashLine()
    {
        try
        {
            const auto path = LocalCrashLogPath();
            if (!path.empty()) asako::AppendCrashLogLine(path, "UWP unhandled exception (details redacted)");
        }
        catch (...) {}
    }

    void ConfigureRustCrashLog()
    {
        try
        {
            const auto path = LocalCrashLogPath();
            if (!path.empty()) asako::RustFfi::Instance().SetCrashLogPath(path);
        }
        catch (...) {}
    }
}

App::App()
{
    Suspending({ this, &App::OnSuspending });

    UnhandledException([](IInspectable const&, UnhandledExceptionEventArgs const& e)
    {
        AppendUnhandledCrashLine();
#if defined _DEBUG && !defined DISABLE_XAML_GENERATED_BREAK_ON_UNHANDLED_EXCEPTION
        if (IsDebuggerPresent())
        {
            auto errorMessage = e.Message();
            (void)errorMessage;
            __debugbreak();
        }
#else
        (void)e;
#endif
    });
}

Frame App::EnsureRootFrame()
{
    Frame rootFrame{ nullptr };
    auto content = Window::Current().Content();
    if (content)
    {
        rootFrame = content.try_as<Frame>();
    }

    if (!rootFrame)
    {
        rootFrame = Frame();
        rootFrame.NavigationFailed({ this, &App::OnNavigationFailed });
        Window::Current().Content(rootFrame);
    }

    if (!rootFrame.Content())
    {
        rootFrame.Navigate(xaml_typename<Asako_View_UWP::MainPage>(), nullptr);
    }

    return rootFrame;
}

void App::OnLaunched(LaunchActivatedEventArgs const& e)
{
    ConfigureRustCrashLog();
    ApplyRememberedLaunchWindowSize();
    Frame rootFrame = EnsureRootFrame();
    if (e.PrelaunchActivated() == false)
    {
        Window::Current().Activate();
    }
    (void)rootFrame;
}

void App::OnFileActivated(FileActivatedEventArgs const& e)
{
    ConfigureRustCrashLog();
    ApplyRememberedLaunchWindowSize();
    Frame rootFrame = EnsureRootFrame();
    Window::Current().Activate();

    std::vector<StorageFile> files;
    for (auto const& item : e.Files())
    {
        if (auto file = item.try_as<StorageFile>())
        {
            files.push_back(file);
        }
    }

    if (!files.empty())
    {
        if (auto page = rootFrame.Content().try_as<Asako_View_UWP::MainPage>())
        {
            winrt::get_self<MainPage>(page)->OpenActivatedFiles(files);
        }
    }
}

void App::OnSuspending(IInspectable const&, SuspendingEventArgs const& e)
{
    try
    {
        if (auto frame = Window::Current().Content().try_as<Frame>())
        {
            if (auto page = frame.Content().try_as<Asako_View_UWP::MainPage>())
            {
                winrt::get_self<Asako_View_UWP::implementation::MainPage>(page)->SaveRememberedWindowSize();
            }
        }
    }
    catch (...) {}
    (void)e;
}

void App::OnNavigationFailed(IInspectable const&, NavigationFailedEventArgs const& e)
{
    throw hresult_error(E_FAIL, hstring(L"Failed to load Page ") + e.SourcePageType().Name);
}
