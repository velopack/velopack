#ifndef VELOPACK_H
#define VELOPACK_H

/* Generated with cbindgen:0.29.4 */

/* THIS FILE IS AUTO-GENERATED - DO NOT EDIT */

#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

/**
 * Result of `vpkc_download_range_delegate_t`: the buffer holds the range.
 */
#define VPKC_RANGE_OK 0

/**
 * Result of `vpkc_download_range_delegate_t`: the download failed, and Velopack tries again.
 */
#define VPKC_RANGE_FAILED 1

/**
 * Result of `vpkc_download_range_delegate_t`: the source cannot download ranges, so the whole package is downloaded.
 */
#define VPKC_RANGE_NOT_SUPPORTED 2

/**
 * The result of a call to check for updates. This can indicate that an update is available, or that an error occurred.
 */
enum vpkc_update_check_t
#if defined(__cplusplus) || __STDC_VERSION__ >= 202311L
  : int8_t
#endif // defined(__cplusplus) || __STDC_VERSION__ >= 202311L
 {
  UPDATE_ERROR = -1,
  UPDATE_AVAILABLE = 0,
  NO_UPDATE_AVAILABLE = 1,
  REMOTE_IS_EMPTY = 2,
};
#ifndef __cplusplus
#if __STDC_VERSION__ >= 202311L
typedef enum vpkc_update_check_t vpkc_update_check_t;
#else
typedef int8_t vpkc_update_check_t;
#endif // __STDC_VERSION__ >= 202311L
#endif // __cplusplus

/**
 * Opaque type for a Velopack UpdateSource. Must be freed with `vpkc_free_update_source`.
 */
typedef void vpkc_update_source_t;

/**
 * A single HTTP header (name and value pair) to be sent with a web request.
 */
typedef struct vpkc_http_header_t {
  /**
   * The name of the HTTP header (eg. "Authorization").
   */
  char *Name;
  /**
   * The value of the HTTP header.
   */
  char *Value;
} vpkc_http_header_t;

/**
 * Options to customize HTTP requests (custom headers, timeout, etc).
 */
typedef struct vpkc_http_options_t {
  /**
   * Additional headers to send with each request.
   */
  struct vpkc_http_header_t **Headers;
  /**
   * The number of elements in the Headers array.
   */
  size_t HeadersCount;
  /**
   * Timeout applied to the entire request (connection + transfer), in milliseconds.
   * The default of 0 means a request may take any time as long as it keeps receiving data.
   */
  uint64_t TimeoutMilliseconds;
} vpkc_http_options_t;

/**
 * User delegate for to fetch a release feed. This function should return the raw JSON string of the release.json feed.
 */
typedef char *(*vpkc_release_feed_delegate_t)(void *p_user_data, const char *psz_releases_name);

/**
 * User delegate for freeing a release feed. This function should free the feed string returned by `vpkc_release_feed_delegate_t`.
 */
typedef void (*vpkc_free_release_feed_t)(void *p_user_data, char *psz_feed);

/**
 * An individual Velopack asset, could refer to an asset on-disk or in a remote package feed.
 */
typedef struct vpkc_asset_t {
  /**
   * The name or Id of the package containing this release.
   */
  char *PackageId;
  /**
   * The version of this release.
   */
  char *Version;
  /**
   * The type of asset (eg. "Full" or "Delta").
   */
  char *Type;
  /**
   * The filename of the update package containing this release.
   */
  char *FileName;
  /**
   * The SHA1 checksum of the update package containing this release.
   */
  char *SHA1;
  /**
   * The SHA256 checksum of the update package containing this release.
   */
  char *SHA256;
  /**
   * The size in bytes of the update package containing this release.
   */
  uint64_t Size;
  /**
   * The release notes in markdown format, as passed to Velopack when packaging the release. This may be an empty string.
   */
  char *NotesMarkdown;
  /**
   * The release notes in HTML format, transformed from Markdown when packaging the release. This may be an empty string.
   */
  char *NotesHtml;
  /**
   * The byte offset of the chunk index trailer inside the package, or 0 if the package has no chunk index.
   */
  uint64_t ChunkIndexOffset;
  /**
   * The byte length of the chunk index trailer inside the package, or 0 if the package has no chunk index.
   */
  uint64_t ChunkIndexLength;
  /**
   * The SHA256 checksum (uppercase hex) of the chunk index trailer, or an empty string if the package has no chunk index.
   */
  char *ChunkIndexSHA256;
} vpkc_asset_t;

/**
 * User delegate for downloading an asset file. This function is expected to download the provided asset
 * to the provided local file path. Througout, you can use the progress callback to write progress reports.
 * The function should return true if the download was successful, false otherwise.
 * Progress
 */
typedef bool (*vpkc_download_asset_delegate_t)(void *p_user_data,
                                               const struct vpkc_asset_t *p_asset,
                                               const char *psz_local_path,
                                               size_t progress_callback_id);

/**
 * User delegate for downloading a part of an asset file. It fills `p_buffer` with `cb_buffer` bytes of the asset,
 * starting at `offset`, and returns `VPKC_RANGE_OK`. An update downloads only the parts of a package that the
 * installed version does not have, if the source can do this.
 * - This is one plain request for exactly these bytes, without retry, resume or checksum: Velopack tries again,
 *   and every byte is verified before it is used.
 * - It is called from up to 4 threads at once.
 * - A call asks for at most 1 MiB, or for one part of the package that is larger (at most 64 MiB).
 * - `VPKC_RANGE_NOT_SUPPORTED` means that this source cannot download ranges: the whole package is then downloaded
 *   with `vpkc_download_asset_delegate_t`. `VPKC_RANGE_FAILED` is a failure, after which the call is made again.
 * - A request that the server lets hang must fail by itself: no timeout is set around this delegate.
 */
typedef int32_t (*vpkc_download_range_delegate_t)(void *p_user_data,
                                                  const struct vpkc_asset_t *p_asset,
                                                  uint64_t offset,
                                                  uint8_t *p_buffer,
                                                  size_t cb_buffer);

/**
 * Options to customise the behaviour of UpdateManager.
 */
typedef struct vpkc_update_options_t {
  /**
   * Allows UpdateManager to update to a version that's lower than the current version (i.e. downgrading).
   * This could happen if a release has bugs and was retracted from the release feed, or if you're using
   * ExplicitChannel to switch channels to another channel where the latest version on that
   * channel is lower than the current version.
   */
  bool AllowVersionDowngrade;
  /**
   * **This option should usually be left None**.
   * Overrides the default channel used to fetch updates.
   * The default channel will be whatever channel was specified on the command line when building this release.
   * For example, if the current release was packaged with '--channel beta', then the default channel will be 'beta'.
   * This allows users to automatically receive updates from the same channel they installed from. This options
   * allows you to explicitly switch channels, for example if the user wished to switch back to the 'stable' channel
   * without having to reinstall the application.
   */
  char *ExplicitChannel;
  /**
   * Set to a negative number (eg. -1) to always download the full update package, instead of only the parts of it that
   * differ from the installed version. Any other value has no effect.
   */
  int32_t MaximumDeltasBeforeFallback;
} vpkc_update_options_t;

/**
 * VelopackLocator provides some utility functions for locating the current app important paths (eg. path to packages, update binary, and so forth).
 */
typedef struct vpkc_locator_config_t {
  /**
   * The root directory of the current app, or the path to the AppImage file on Linux.
   */
  char *RootAppDir;
  /**
   * The path to the Update.exe binary.
   */
  char *UpdateExePath;
  /**
   * The directory where Velopack keeps the state of the updates of this user. Empty means the default one.
   */
  char *PackagesDir;
  /**
   * The current app manifest.
   */
  char *ManifestPath;
  /**
   * The directory containing the application's user binaries.
   */
  char *CurrentBinaryDir;
  /**
   * Whether the current application is portable or installed.
   */
  bool IsPortable;
} vpkc_locator_config_t;

/**
 * Opaque type for the Velopack UpdateManager. Must be freed with `vpkc_free_update_manager`.
 */
typedef void vpkc_update_manager_t;

/**
 * Holds information about the current version and pending updates, such as how many there are, and access to release notes.
 */
typedef struct vpkc_update_info_t {
  /**
   * The available version that we are updating to.
   */
  struct vpkc_asset_t *TargetFullRelease;
  /**
   * No longer used and never set: every update is made directly from the installed version.
   */
  struct vpkc_asset_t *BaseRelease;
  /**
   * No longer used and always empty: every update is made directly from the installed version.
   */
  struct vpkc_asset_t **DeltasToTarget;
  /**
   * The number of elements in the DeltasToTarget array.
   */
  size_t DeltasToTargetCount;
  /**
   * True if the update is a version downgrade or lateral move (such as when switching channels to the same version number).
   * In this case, any local packages on disk newer than the downloaded version will be deleted.
   */
  bool IsDowngrade;
} vpkc_update_info_t;

/**
 * Progress callback function.
 */
typedef void (*vpkc_progress_callback_t)(void *p_user_data, size_t progress);

/**
 * VelopackApp startup hook callback function.
 */
typedef void (*vpkc_hook_callback_t)(void *p_user_data, const char *psz_app_version);

/**
 * Log callback function.
 */
typedef void (*vpkc_log_callback_t)(void *p_user_data,
                                    const char *psz_level,
                                    const char *psz_message);

#ifdef __cplusplus
extern "C" {
#endif // __cplusplus

/**
 * Create a new FileSource update source for a given file path.
 * @param psz_file_path The path to a local directory containing updates.
 * @returns A new vpkc_update_source_t instance, or null on error.
 */
vpkc_update_source_t *vpkc_new_source_file(const char *psz_file_path);

/**
 * Create a new HttpSource update source for a given HTTP URL.
 * @param psz_http_url The URL to a remote update server.
 * @returns A new vpkc_update_source_t instance, or null on error.
 */
vpkc_update_source_t *vpkc_new_source_http_url(const char *psz_http_url);

/**
 * Create a new HttpSource update source for a given HTTP URL, with custom HTTP options.
 * @param psz_http_url The URL to a remote update server.
 * @param p_options Optional HTTP options (custom headers, timeout). Can be null.
 * @returns A new vpkc_update_source_t instance, or null on error.
 */
vpkc_update_source_t *vpkc_new_source_http_url_with_options(const char *psz_http_url,
                                                            struct vpkc_http_options_t *p_options);

/**
 * Create a new GithubSource update source for a GitHub repository.
 * @param psz_repo_url The GitHub repository URL (e.g. "https://github.com/user/repo").
 * @param psz_access_token Optional access token for private repositories (can be null).
 * @param b_prerelease Whether to include pre-release versions.
 * @returns A new vpkc_update_source_t instance, or null on error.
 */
vpkc_update_source_t *vpkc_new_source_github(const char *psz_repo_url,
                                             const char *psz_access_token,
                                             bool b_prerelease);

/**
 * Create a new GitlabSource update source for a GitLab repository.
 * @param psz_repo_url The GitLab repository URL (e.g. "https://gitlab.com/user/repo").
 * @param psz_access_token Optional access token for private repositories (can be null).
 * @param b_prerelease Whether to include pre-release versions.
 * @returns A new vpkc_update_source_t instance, or null on error.
 */
vpkc_update_source_t *vpkc_new_source_gitlab(const char *psz_repo_url,
                                             const char *psz_access_token,
                                             bool b_prerelease);

/**
 * Create a new GiteaSource update source for a Gitea repository.
 * @param psz_repo_url The Gitea repository URL (e.g. "https://gitea.example.com/user/repo").
 * @param psz_access_token Optional access token for private repositories (can be null).
 * @param b_prerelease Whether to include pre-release versions.
 * @returns A new vpkc_update_source_t instance, or null on error.
 */
vpkc_update_source_t *vpkc_new_source_gitea(const char *psz_repo_url,
                                            const char *psz_access_token,
                                            bool b_prerelease);

/**
 * Create a new VelopackFlowSource update source for Velopack Flow.
 * @param psz_base_uri Optional base URI for the Velopack Flow API (can be null for default).
 * @returns A new vpkc_update_source_t instance, or null on error.
 */
vpkc_update_source_t *vpkc_new_source_velopack_flow(const char *psz_base_uri);

/**
 * Create a new _CUSTOM_ update source with user-provided callbacks to fetch release feeds and download assets.
 * You can report download progress using `vpkc_source_report_progress`. Note that the callbacks must be valid
 * for the lifetime of any UpdateManager's that use this source. You should call `vpkc_free_source` to free the source,
 * but note that if the source is still in use by an UpdateManager, it will not be freed until the UpdateManager is freed.
 * Therefore to avoid possible issues, it is recommended to create this type of source once for the lifetime of your application.
 * A source created with this function always downloads whole packages; see `vpkc_new_source_custom_callback_with_range`.
 * @param cb_release_feed A callback to fetch the release feed.
 * @param cb_free_release_feed A callback to free the memory allocated by `cb_release_feed`.
 * @param cb_download_entry A callback to download an asset.
 * @param p_user_data Optional user data to be passed to the callbacks.
 * @returns A new vpkc_update_source_t instance, or null on error. If null, the error will be available via `vpkc_get_last_error`.
 */
vpkc_update_source_t *vpkc_new_source_custom_callback(vpkc_release_feed_delegate_t cb_release_feed,
                                                      vpkc_free_release_feed_t cb_free_release_feed,
                                                      vpkc_download_asset_delegate_t cb_download_entry,
                                                      void *p_user_data);

/**
 * Create a new _CUSTOM_ update source like `vpkc_new_source_custom_callback`, with one more callback that downloads
 * a part of an asset. With it, an update downloads only the parts of a package that the installed version does not have.
 * @param cb_release_feed A callback to fetch the release feed.
 * @param cb_free_release_feed A callback to free the memory allocated by `cb_release_feed`.
 * @param cb_download_entry A callback to download an asset.
 * @param cb_download_range A callback to download a part of an asset, or null if the source always downloads whole packages.
 * @param p_user_data Optional user data to be passed to the callbacks.
 * @returns A new vpkc_update_source_t instance, or null on error. If null, the error will be available via `vpkc_get_last_error`.
 */
vpkc_update_source_t *vpkc_new_source_custom_callback_with_range(vpkc_release_feed_delegate_t cb_release_feed,
                                                                 vpkc_free_release_feed_t cb_free_release_feed,
                                                                 vpkc_download_asset_delegate_t cb_download_entry,
                                                                 vpkc_download_range_delegate_t cb_download_range,
                                                                 void *p_user_data);

/**
 * Sends a progress update to the callback with the specified ID. This is used by custom
 * update sources created with `vpkc_new_source_custom_callback` to report download progress.
 * @param progress_callback_id The ID of the progress callback to send the update to.
 * @param progress The progress value to send (0-100).
 */
void vpkc_source_report_progress(size_t progress_callback_id, int16_t progress);

/**
 * Frees a vpkc_update_source_t instance.
 * @param p_source The source to free.
 */
void vpkc_free_source(vpkc_update_source_t *p_source);

/**
 * Create a new UpdateManager instance.
 * @param psz_url_or_path Location of the http update server url or path to the local update directory.
 * @param p_options Optional extra configuration for update manager.
 * @param p_locator Optional explicit path configuration for Velopack. If null, the default locator will be used.
 * @param p_manager A pointer to where the new vpkc_update_manager_t* instance will be stored.
 * @returns True if the update manager was created successfully, false otherwise. If false, the error will be available via `vpkc_get_last_error`.
 */
bool vpkc_new_update_manager(const char *psz_url_or_path,
                             struct vpkc_update_options_t *p_options,
                             struct vpkc_locator_config_t *p_locator,
                             vpkc_update_manager_t **p_manager);

/**
 * Create a new UpdateManager instance which retrieves updates from the hosted Velopack Flow service (https://velopack.io).
 * This is a convenience function which is equivalent to creating a VelopackFlowSource and calling vpkc_new_update_manager_with_source.
 * @param p_options Optional extra configuration for update manager.
 * @param p_locator Optional explicit path configuration for Velopack. If null, the default locator will be used.
 * @param p_manager A pointer to where the new vpkc_update_manager_t* instance will be stored.
 * @returns True if the update manager was created successfully, false otherwise. If false, the error will be available via `vpkc_get_last_error`.
 */
bool vpkc_new_update_manager_flow(struct vpkc_update_options_t *p_options,
                                  struct vpkc_locator_config_t *p_locator,
                                  vpkc_update_manager_t **p_manager);

/**
 * Create a new UpdateManager instance with a custom UpdateSource.
 * @param p_source A pointer to a custom UpdateSource.
 * @param p_options Optional extra configuration for update manager.
 * @param p_locator Optional explicit path configuration for Velopack. If null, the default locator will be used.
 * @param p_manager A pointer to where the new vpkc_update_manager_t* instance will be stored.
 * @returns True if the update manager was created successfully, false otherwise. If false, the error will be available via `vpkc_get_last_error`.
 */
bool vpkc_new_update_manager_with_source(vpkc_update_source_t *p_source,
                                         struct vpkc_update_options_t *p_options,
                                         struct vpkc_locator_config_t *p_locator,
                                         vpkc_update_manager_t **p_manager);

/**
 * Returns the currently installed version of the app.
 * @param p_manager The update manager instance.
 * @param psz_version A buffer to store the version string.
 * @param c_version The size of the `psz_version` buffer.
 * @returns The number of characters written to `psz_version` (including null terminator), or the required buffer size if the buffer is too small.
 */
size_t vpkc_get_current_version(vpkc_update_manager_t *p_manager,
                                char *psz_version,
                                size_t c_version);

/**
 * Returns the currently installed app id.
 * @param p_manager The update manager instance.
 * @param psz_id A buffer to store the app id string.
 * @param c_id The size of the `psz_id` buffer.
 * @returns The number of characters written to `psz_id` (including null terminator), or the required buffer size if the buffer is too small.
 */
size_t vpkc_get_app_id(vpkc_update_manager_t *p_manager,
                       char *psz_id,
                       size_t c_id);

/**
 * Returns the release notes (markdown) of the currently installed version, as provided to `vpk pack --releaseNotes`.
 * @param p_manager The update manager instance.
 * @param psz_notes A buffer to store the release notes string.
 * @param c_notes The size of the `psz_notes` buffer.
 * @returns The number of characters written to `psz_notes` (including null terminator), or the required buffer size if the buffer is too small.
 * Returns 0 if the release was packed without release notes.
 */
size_t vpkc_get_current_release_notes_markdown(vpkc_update_manager_t *p_manager,
                                               char *psz_notes,
                                               size_t c_notes);

/**
 * Returns the release notes (rendered HTML) of the currently installed version, as provided to `vpk pack --releaseNotes`.
 * @param p_manager The update manager instance.
 * @param psz_notes A buffer to store the release notes string.
 * @param c_notes The size of the `psz_notes` buffer.
 * @returns The number of characters written to `psz_notes` (including null terminator), or the required buffer size if the buffer is too small.
 * Returns 0 if the release was packed without release notes.
 */
size_t vpkc_get_current_release_notes_html(vpkc_update_manager_t *p_manager,
                                           char *psz_notes,
                                           size_t c_notes);

/**
 * Returns whether the app is in portable mode. On Windows this can be true or false.
 * On MacOS and Linux this will always be true.
 * @param p_manager The update manager instance.
 * @returns True if the app is in portable mode, false otherwise.
 */
bool vpkc_is_portable(vpkc_update_manager_t *p_manager);

/**
 * Returns an asset if there is an update downloaded which still needs to be applied.
 * You can pass this asset to `vpkc_wait_exit_then_apply_updates` to apply the update.
 * @param p_manager The update manager instance.
 * @param p_asset A pointer to where the new vpkc_asset_t* instance will be stored.
 * @returns True if there is an update pending restart, false otherwise.
 */
bool vpkc_update_pending_restart(vpkc_update_manager_t *p_manager, struct vpkc_asset_t **p_asset);

/**
 * Checks for updates. If there are updates available, this method will return an
 * UpdateInfo object containing the latest available release.
 * @param p_manager The update manager instance.
 * @param p_update A pointer to where the new vpkc_update_info_t* instance will be stored if an update is available.
 * @returns A `vpkc_update_check_t` value indicating the result of the check. If an update is available, the value will be `HasUpdate` and `p_update` will be populated.
 */
vpkc_update_check_t vpkc_check_for_updates(vpkc_update_manager_t *p_manager,
                                           struct vpkc_update_info_t **p_update);

/**
 * Downloads the specified updates to the local app packages directory. Progress is reported back to the caller via an optional callback.
 * This function will acquire a global update lock so may fail if there is already another update operation in progress.
 * @param p_manager The update manager instance.
 * @param p_update The update info object from `vpkc_check_for_updates`.
 * @param cb_progress An optional callback to report download progress (0-100).
 * @param p_user_data Optional user data to be passed to the progress callback.
 * @returns true on success, false on failure. If false, the error will be available via `vpkc_get_last_error`.
 */
bool vpkc_download_updates(vpkc_update_manager_t *p_manager,
                           struct vpkc_update_info_t *p_update,
                           vpkc_progress_callback_t cb_progress,
                           void *p_user_data);

/**
 * This will launch the Velopack updater and tell it to wait for this program to exit gracefully.
 * You should then clean up any state and exit your app. The updater will apply updates and then
 * (if specified) restart your app. The updater will only wait for 60 seconds before giving up.
 * @param p_manager The update manager instance.
 * @param p_asset The asset to apply. This can be from `vpkc_update_pending_restart` or `vpkc_update_info_get_target_asset`.
 * @param b_silent True to attempt to apply the update without showing any UI.
 * @param b_restart True to restart the app after the update is applied.
 * @param p_restart_args An array of command line arguments to pass to the new process when it's restarted.
 * @param c_restart_args The number of arguments in `p_restart_args`.
 * @returns true on success, false on failure. If false, the error will be available via `vpkc_get_last_error`.
 */
bool vpkc_wait_exit_then_apply_updates(vpkc_update_manager_t *p_manager,
                                       struct vpkc_asset_t *p_asset,
                                       bool b_silent,
                                       bool b_restart,
                                       char **p_restart_args,
                                       size_t c_restart_args);

/**
 * This will launch the Velopack updater and optionally wait for a program to exit gracefully.
 * This method is unsafe because it does not necessarily wait for any / the correct process to exit
 * before applying updates. The `vpkc_wait_exit_then_apply_updates` method is recommended for most use cases.
 * If dw_wait_pid is 0, the updater will not wait for any process to exit before applying updates (Not Recommended).
 * @param p_manager The update manager instance.
 * @param p_asset The asset to apply. This can be from `vpkc_update_pending_restart` or `vpkc_update_info_get_target_asset`.
 * @param b_silent True to attempt to apply the update without showing any UI.
 * @param dw_wait_pid The process ID to wait for before applying updates. If 0, the updater will not wait.
 * @param b_restart True to restart the app after the update is applied.
 * @param p_restart_args An array of command line arguments to pass to the new process when it's restarted.
 * @param c_restart_args The number of arguments in `p_restart_args`.
 * @returns true on success, false on failure. If false, the error will be available via `vpkc_get_last_error`.
 */
bool vpkc_unsafe_apply_updates(vpkc_update_manager_t *p_manager,
                               struct vpkc_asset_t *p_asset,
                               bool b_silent,
                               uint32_t dw_wait_pid,
                               bool b_restart,
                               char **p_restart_args,
                               size_t c_restart_args);

/**
 * Frees a vpkc_update_manager_t instance.
 * @param p_manager The update manager instance to free.
 */
void vpkc_free_update_manager(vpkc_update_manager_t *p_manager);

/**
 * Frees a vpkc_update_info_t instance.
 * @param p_update_info The update info instance to free.
 */
void vpkc_free_update_info(struct vpkc_update_info_t *p_update_info);

/**
 * Frees a vpkc_asset_t instance.
 * @param p_asset The asset instance to free.
 */
void vpkc_free_asset(struct vpkc_asset_t *p_asset);

/**
 * VelopackApp helps you to handle app activation events correctly.
 * This should be used as early as possible in your application startup code.
 * (eg. the beginning of main() or wherever your entry point is).
 * This function will not return in some cases.
 * @param p_user_data Optional user data to be passed to the callbacks.
 */
void vpkc_app_run(void *p_user_data);

/**
 * Set whether to automatically apply downloaded updates on startup. This is ON by default.
 * @param b_auto_apply True to automatically apply updates, false otherwise.
 */
void vpkc_app_set_auto_apply_on_startup(bool b_auto_apply);

/**
 * Override the command line arguments used by VelopackApp. (by default this is env::args().skip(1))
 * @param p_args An array of command line arguments.
 * @param c_args The number of arguments in `p_args`.
 */
void vpkc_app_set_args(char **p_args, size_t c_args);

/**
 * VelopackLocator provides some utility functions for locating the current app important paths (eg. path to packages, update binary, and so forth).
 * @param p_locator The locator configuration to use.
 */
void vpkc_app_set_locator(struct vpkc_locator_config_t *p_locator);

/**
 * Sets a callback to be run after the app is installed.
 * WARNING: FastCallback hooks are run during critical stages of Velopack operations.
 * Your code will be run and then the process will exit.
 * If your code has not completed within 30 seconds, it will be terminated.
 * Only supported on windows; On other operating systems, this will never be called.
 * @param cb_after_install The callback to run after the app is installed. The callback takes a user data pointer and the version of the app as a string.
 */
void vpkc_app_set_hook_after_install(vpkc_hook_callback_t cb_after_install);

/**
 * Sets a callback to be run before the app is uninstalled.
 * WARNING: FastCallback hooks are run during critical stages of Velopack operations.
 * Your code will be run and then the process will exit.
 * If your code has not completed within 30 seconds, it will be terminated.
 * Only supported on windows; On other operating systems, this will never be called.
 * @param cb_before_uninstall The callback to run before the app is uninstalled. The callback takes a user data pointer and the version of the app as a string.
 */
void vpkc_app_set_hook_before_uninstall(vpkc_hook_callback_t cb_before_uninstall);

/**
 * Sets a callback to be run before the app is updated.
 * WARNING: FastCallback hooks are run during critical stages of Velopack operations.
 * Your code will be run and then the process will exit.
 * If your code has not completed within 30 seconds, it will be terminated.
 * Only supported on windows; On other operating systems, this will never be called.
 * @param cb_before_update The callback to run before the app is updated. The callback takes a user data pointer and the version of the app as a string.
 */
void vpkc_app_set_hook_before_update(vpkc_hook_callback_t cb_before_update);

/**
 * Sets a callback to be run after the app is updated.
 * WARNING: FastCallback hooks are run during critical stages of Velopack operations.
 * Your code will be run and then the process will exit.
 * If your code has not completed within 30 seconds, it will be terminated.
 * Only supported on windows; On other operating systems, this will never be called.
 * @param cb_after_update The callback to run after the app is updated. The callback takes a user data pointer and the version of the app as a string.
 */
void vpkc_app_set_hook_after_update(vpkc_hook_callback_t cb_after_update);

/**
 * This hook is triggered when the application is started for the first time after installation.
 * @param cb_first_run The callback to run on first run. The callback takes a user data pointer and the version of the app as a string.
 */
void vpkc_app_set_hook_first_run(vpkc_hook_callback_t cb_first_run);

/**
 * This hook is triggered when the application is restarted by Velopack after installing updates.
 * @param cb_restarted The callback to run after the app is restarted. The callback takes a user data pointer and the version of the app as a string.
 */
void vpkc_app_set_hook_restarted(vpkc_hook_callback_t cb_restarted);

/**
 * Get the last error message that occurred in the Velopack library.
 * @param psz_error A buffer to store the error message.
 * @param c_error The size of the `psz_error` buffer.
 * @returns The number of characters written to `psz_error` (including null terminator). If the return value is greater than `c_error`, the buffer was too small and the message was truncated.
 */
size_t vpkc_get_last_error(char *psz_error,
                           size_t c_error);

/**
 * Set a custom log callback. This will be called for all log messages generated by the Velopack library.
 * @param cb_log The callback to call with log messages. The callback takes a user data pointer, a log level, and the log message as a string.
 * @param p_user_data Optional user data to be passed to the callback.
 */
void vpkc_set_logger(vpkc_log_callback_t cb_log,
                     void *p_user_data);

#ifdef __cplusplus
}  // extern "C"
#endif  // __cplusplus

#endif  /* VELOPACK_H */
