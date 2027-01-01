#!/bin/sh
# Builds ingame/qzi-ingame.jar. Needs a JDK 21 and asm-9.9.jar + asm-commons-9.9.jar + asm-tree-9.9.jar in the folder $1.
# ASM gets its own package name, because Fabric brings another copy that must not be replaced.
set -e
cd "$(dirname "$0")"; lib=$(cd "$1" && pwd); tmp=$(mktemp -d)
javac --release 21 -d "$tmp/c" -cp "$lib/asm-9.9.jar" src/qzi/ingame/*.java
javac -d "$tmp/t" -cp "$lib/asm-9.9.jar:$lib/asm-commons-9.9.jar" Relocate.java
java -cp "$tmp/t:$lib/asm-9.9.jar:$lib/asm-commons-9.9.jar:$lib/asm-tree-9.9.jar" Relocate "$lib/asm-9.9.jar" "$tmp/c" qzi-ingame.jar
rm -r "$tmp"
