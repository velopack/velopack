// C++ source-test harness for Velopack.Deployment.Tests.
//
// Invocation contract (shared by every language harness):
//   harness <config.json>
// The result JSON is written to stdout as the LAST line; all log noise goes to stderr.
// Exit 0 on success, exit 1 on failure (still emitting {"ok":false,"error":...} as the last stdout line).
//
// Config schema:
//   { "source":  { "kind":"file|http|gitea|gitlab|github|custom", "url":"...", "token":null, "prerelease":false,
//                  "headers": { "name": "value" },     (http: sent with every request)
//                  "ranges": "ranges|throws-once|unsupported|inherited" },   (custom: see FolderSourceWithRanges)
//     "locator": { PascalCase VelopackLocatorConfig fields },
//     "channel": "stable",
//     "action":  "check" | "download" }
// After a download the result has the version of the update that waits to be applied, and for a custom source how
// often its range method and its download of a whole package were called.

#include <atomic>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <memory>
#include <optional>
#include <stdexcept>
#include <string>
#include <vector>

#include <nlohmann/json.hpp>

#include "Velopack.hpp"

using json = nlohmann::json;

namespace {

// A custom source over a folder that holds a feed and its packages, as it was written before sources could download
// ranges: it has no range method of its own.
class FolderSource : public Velopack::IUpdateSource {
public:
    explicit FolderSource(std::filesystem::path folder) : m_folder(std::move(folder)) {}

    std::atomic<int> rangeCalls{0};
    std::atomic<int> wholeDownloads{0};

    const std::string GetReleaseFeed(const std::string releasesName) override {
        std::ifstream feed(m_folder / releasesName);
        return std::string(std::istreambuf_iterator<char>(feed), std::istreambuf_iterator<char>());
    }

    bool DownloadReleaseEntry(const Velopack::VelopackAsset& asset, const std::string localFilePath,
                              Velopack::vpkc_progress_send_t progress) override {
        ++wholeDownloads;
        std::filesystem::copy_file(m_folder / asset.FileName, localFilePath,
                                   std::filesystem::copy_options::overwrite_existing);
        progress(100);
        return true;
    }

protected:
    std::filesystem::path m_folder;
};

// The same source with a range method. `ranges` says what it does:
//   "ranges"       it reads the bytes out of the package
//   "throws-once"  the same, but the first call throws
//   "unsupported"  it says that the source cannot download ranges
class FolderSourceWithRanges : public FolderSource {
public:
    FolderSourceWithRanges(std::filesystem::path folder, std::string ranges)
        : FolderSource(std::move(folder)), m_ranges(std::move(ranges)) {}

    int32_t DownloadReleaseEntryRange(const Velopack::VelopackAsset& asset, uint64_t offset, uint8_t* buffer,
                                      size_t length) override {
        int call = ++rangeCalls;
        if (m_ranges == "unsupported") {
            return VPKC_RANGE_NOT_SUPPORTED;
        }
        if (m_ranges == "throws-once" && call == 1) {
            throw std::runtime_error("the first range fails");
        }
        std::ifstream package(m_folder / asset.FileName, std::ios::binary);
        package.seekg(static_cast<std::streamoff>(offset));
        package.read(reinterpret_cast<char*>(buffer), static_cast<std::streamsize>(length));
        return static_cast<size_t>(package.gcount()) == length ? VPKC_RANGE_OK : VPKC_RANGE_FAILED;
    }

private:
    std::string m_ranges;
};

std::unique_ptr<Velopack::IUpdateSourcePointer> build_source(const json& s) {
    const std::string kind = s.at("kind").get<std::string>();
    const std::string url = s.at("url").get<std::string>();
    std::string token;
    if (s.contains("token") && !s.at("token").is_null()) {
        token = s.at("token").get<std::string>();
    }
    bool prerelease = s.value("prerelease", false);

    if (kind == "file") {
        return std::make_unique<Velopack::FileSource>(url);
    } else if (kind == "http") {
        if (!s.contains("headers")) {
            return std::make_unique<Velopack::HttpSource>(url);
        }
        Velopack::HttpOptions options{};
        for (const auto& [name, value] : s.at("headers").items()) {
            options.Headers.push_back({name, value.get<std::string>()});
        }
        return std::make_unique<Velopack::HttpSource>(url, options);
    } else if (kind == "custom") {
        const std::string ranges = s.at("ranges").get<std::string>();
        if (ranges == "inherited") {
            return std::make_unique<FolderSource>(url);
        }
        return std::make_unique<FolderSourceWithRanges>(url, ranges);
    } else if (kind == "github") {
        return std::make_unique<Velopack::GithubSource>(url, token, prerelease);
    } else if (kind == "gitlab") {
        return std::make_unique<Velopack::GitlabSource>(url, token, prerelease);
    } else if (kind == "gitea") {
        return std::make_unique<Velopack::GiteaSource>(url, token, prerelease);
    }
    throw std::runtime_error("unknown source kind: " + kind);
}

int run(const std::string& configPath) {
    std::ifstream cfgFile(configPath);
    if (!cfgFile) {
        throw std::runtime_error("could not open config file: " + configPath);
    }
    json config;
    cfgFile >> config;

    const json& loc = config.at("locator");
    Velopack::VelopackLocatorConfig locator;
    locator.RootAppDir = loc.at("RootAppDir").get<std::string>();
    locator.UpdateExePath = loc.at("UpdateExePath").get<std::string>();
    locator.PackagesDir = loc.at("PackagesDir").get<std::string>();
    locator.ManifestPath = loc.at("ManifestPath").get<std::string>();
    locator.CurrentBinaryDir = loc.at("CurrentBinaryDir").get<std::string>();
    locator.IsPortable = loc.at("IsPortable").get<bool>();

    const std::string channel = config.at("channel").get<std::string>();
    Velopack::UpdateOptions options;
    options.AllowVersionDowngrade = false;
    options.ExplicitChannel = channel;
    options.MaximumDeltasBeforeFallback = 10;

    auto source = build_source(config.at("source"));
    // the manager owns the source from here on and lives as long as this function
    FolderSource* customSource = dynamic_cast<FolderSource*>(source.get());
    Velopack::UpdateManager manager(std::move(source), &options, &locator);

    std::optional<Velopack::UpdateInfo> update = manager.CheckForUpdates();

    json result;
    result["ok"] = true;
    result["updateAvailable"] = update.has_value();
    if (update.has_value()) {
        result["targetVersion"] = update->TargetFullRelease.Version;
    } else {
        result["targetVersion"] = nullptr;
    }

    const std::string action = config.value("action", std::string("check"));
    if (action == "download") {
        if (!update.has_value()) {
            throw std::runtime_error("no update available to download");
        }
        manager.DownloadUpdates(update.value());
        std::optional<Velopack::VelopackAsset> pending = manager.UpdatePendingRestart();
        if (pending.has_value()) {
            result["pendingVersion"] = pending->Version;
        } else {
            result["pendingVersion"] = nullptr;
        }
        if (customSource != nullptr) {
            result["rangeCalls"] = customSource->rangeCalls.load();
            result["wholeDownloads"] = customSource->wholeDownloads.load();
        }
    }

    std::cout << result.dump() << std::endl;
    return 0;
}

}  // namespace

int main(int argc, char** argv) {
    if (argc < 2) {
        json err;
        err["ok"] = false;
        err["error"] = "usage: harness <config.json>";
        std::cout << err.dump() << std::endl;
        return 1;
    }

    try {
        return run(argv[1]);
    } catch (const std::exception& ex) {
        std::cerr << ex.what() << std::endl;
        json err;
        err["ok"] = false;
        err["error"] = ex.what();
        std::cout << err.dump() << std::endl;
        return 1;
    } catch (...) {
        json err;
        err["ok"] = false;
        err["error"] = "unknown fatal error";
        std::cout << err.dump() << std::endl;
        return 1;
    }
}
