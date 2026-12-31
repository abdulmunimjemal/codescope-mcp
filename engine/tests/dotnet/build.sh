#!/bin/sh
# Makes the two assemblies beside this from their sources. Only needed after a change to those.
cd "$(dirname "$0")" || exit 1
csc="$(dirname "$(dotnet --list-sdks | tail -1 | sed 's/^\([^ ]*\) \[\(.*\)\]$/\2\/\1\/x/')")/Roslyn/bincore/csc.dll"
set -- -noconfig -nostdlib -nologo -deterministic -optimize -debug- -target:library -langversion:latest -nowarn:CS0114,CS0108,CS8597,CS0626
dotnet "$csc" "$@" -runtimemetadataversion:v4.0.30319 -out:System.Runtime.dll Core.cs
dotnet "$csc" "$@" -r:System.Runtime.dll -out:Parts.dll Parts.cs
