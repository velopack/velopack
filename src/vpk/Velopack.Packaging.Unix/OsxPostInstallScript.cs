namespace Velopack.Packaging.Unix;

/// <summary>The script which the .pkg installer runs once the app is in place, whichever tool builds the package.</summary>
public static class OsxPostInstallScript
{
    public static string Create(string appId, string bundleName)
    {
        // https://stackoverflow.com/questions/35619036/open-app-after-installation-from-pkg-file-in-mac
        // This file may be checked out with CRLF on Windows, and /bin/sh does not accept a carriage return.
        return $"""
            #!/bin/sh
            rm -rf /tmp/velopack/{appId}
            sudo -u "$USER" rm -rf ~/Library/Caches/velopack/{appId}
            sudo -u "$USER" env VELOPACK_FIRSTRUN=1 open "$2/{bundleName}/"
            exit 0
            """.ReplaceLineEndings("\n");
    }
}
