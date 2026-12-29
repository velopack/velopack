using System;
using System.Collections.Generic;
using Velopack.Logging;

namespace Velopack.Locators
{
    /// <summary>
    /// An interface describing where Velopack can find key folders and files.
    /// </summary>
    public interface IVelopackLocator
    {
        /// <summary> The unique application Id. This is used in various app paths. </summary>
        string? AppId { get; }

        /// <summary> 
        /// The root directory of the application. On Windows, this folder contains all 
        /// the application files, but that may not be the case on other operating systems. 
        /// </summary>
        string? RootAppDir { get; }

        /// <summary>
        /// The directory in which Velopack keeps its state for this user, such as what is known about downloaded updates. Null or
        /// empty is the default directory, which all applications of a user share.
        /// </summary>
        string? PackagesDir { get; }

        /// <summary> The directory in which versioned application files are stored. </summary>
        string? AppContentDir { get; }

        /// <summary> The temporary folder of the OS. </summary>
        [Obsolete("Velopack no longer keeps temporary files of the app. This is the temporary folder of the OS.")]
        string? AppTempDir { get; }

        /// <summary> The path to the current Update.exe or similar on other operating systems. </summary>
        string? UpdateExePath { get; }

        /// <summary> The currently installed version of the application, or null if the app is not installed. </summary>
        SemanticVersion? CurrentlyInstalledVersion { get; }

        /// <summary> The path from <see cref="AppContentDir"/> to this executable. </summary>
        string? ThisExeRelativePath { get; }

        /// <summary> The release channel this package was built for. </summary>
        string? Channel { get; }

        /// <summary> The Application User Model ID for this app, used for taskbar grouping and toast notifications on Windows. </summary>
        string? AppUserModelId { get; }
        
        /// <summary> The logging interface to use for Velopack diagnostic messages. </summary>
        IVelopackLogger Log { get; }
        
        /// <summary>
        /// A flag indicating if this is a portable build, and that the settings should be self-contained in the package.
        /// On Windows, this is true for portable builds, and false for non-portable builds which were installed by Setup.exe
        /// On OSX and Linux, this is always false, because settings and application files should be stored in the user's 
        /// home directory.
        /// </summary>
        bool IsPortable { get; }
        
        /// <summary>
        /// Provides an abstraction for dealing with the dotnet Process API. This is used to start processes and
        /// get information about the current process.
        /// </summary>
        IProcessImpl Process { get; }
        
        /// <summary>
        /// Add a logger to the list of loggers. This will be used to log messages from Velopack.
        /// </summary>
        /// <param name="logger"></param>
        void AddLogger(IVelopackLogger logger);
        
        /// <summary>
        /// No longer used: packages are not kept. Returns an empty list.
        /// </summary>
        [Obsolete("Packages are no longer kept. See UpdateManager.UpdatePendingRestart for the update that is ready.")]
        List<VelopackAsset> GetLocalPackages();

        /// <summary>
        /// No longer used: packages are not kept. Returns null.
        /// </summary>
        [Obsolete("Packages are no longer kept. See UpdateManager.UpdatePendingRestart for the update that is ready.")]
        VelopackAsset? GetLatestLocalFullPackage();

        /// <summary>
        /// Unique identifier for this user which is used to calculate whether this user is eligible for 
        /// staged roll outs.
        /// </summary>
        Guid? GetOrCreateStagedUserId();
    }
}