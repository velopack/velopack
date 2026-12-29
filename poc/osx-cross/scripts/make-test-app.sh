#!/bin/bash
# Builds a self-contained .NET app for macOS, laid out like a real vpk input. Usage: make-test-app.sh <outdir> [rid] [version]
set -euo pipefail
out=$1; rid=${2:-osx-arm64}; version=${3:-1.0.0}
src=$(mktemp -d); trap 'rm -rf "$src"' EXIT
cat > "$src/Hello.csproj" <<X
<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net10.0</TargetFramework>
<InvariantGlobalization>true</InvariantGlobalization><Version>$version</Version></PropertyGroup></Project>
X
cat > "$src/Program.cs" <<'X'
System.Console.WriteLine($"hello from {System.Runtime.InteropServices.RuntimeInformation.RuntimeIdentifier} {typeof(Program).Assembly.GetName().Version}");
X
mkdir -p "$out"
dotnet publish "$src" -c Release -r "$rid" --self-contained -o "$out" -v q --nologo
