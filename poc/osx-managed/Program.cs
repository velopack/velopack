using System.Security.Cryptography.X509Certificates;
using OsxManaged;

// osx-managed sign <app> <entitlements> <UpdateMac entitlements> [p12 password-file ca.pem timestamp-url|none]
// osx-managed pkg <app> <title> <postinstall|-> <out.pkg> [p12 password-file ca.pem timestamp-url|none]
static Identity LoadIdentity(string[] a)
{
    if (a.Length == 0) return new Identity(null, [], null);
    var chain = new X509Certificate2Collection();
    chain.ImportFromPemFile(a[2]);
    return new Identity(X509CertificateLoader.LoadPkcs12FromFile(a[0], File.ReadAllText(a[1]).TrimEnd(), 
            OperatingSystem.IsMacOS() ? X509KeyStorageFlags.DefaultKeySet : X509KeyStorageFlags.EphemeralKeySet),
        chain, a[3] == "none" ? null : a[3]);
}

switch (args) {
case ["sign", var app, var ent, var update, .. var id]:
    new Bundle(LoadIdentity(id), File.ReadAllText(ent), File.ReadAllText(update)).Sign(app.TrimEnd('/'));
    return 0;
case ["pkg", var app, var title, var post, var output, .. var id]:
    FlatPackage.Build(app.TrimEnd('/'), title, post == "-" ? null : post, output, LoadIdentity(id));
    return 0;
default:
    Console.Error.WriteLine("usage: osx-managed sign|pkg ...");
    return 2;
}
