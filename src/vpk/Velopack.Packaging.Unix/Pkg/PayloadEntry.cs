#nullable enable
namespace Velopack.Packaging.Unix.Pkg;

/// <summary>A file, directory or link in a Payload, as its bill of materials lists it.</summary>
/// <param name="Parent">The index of the directory it is in. The root "." is the first entry, and its own parent.</param>
/// <param name="Name">The last segment of its path.</param>
/// <param name="Mode">The type and permission bits, see <see cref="UnixMetadata"/>.</param>
/// <param name="ModifiedTime">Seconds since 1970.</param>
/// <param name="Size">The length of a file, or of the target of a link. 0 for a directory.</param>
/// <param name="Checksum">POSIX cksum of the content. 0 for a directory.</param>
/// <param name="LinkTarget">Null unless it is a link.</param>
public sealed record PayloadEntry(int Parent, string Name, int Mode, uint ModifiedTime, uint Size, uint Checksum, string? LinkTarget);
