# Builds the launcher, the installer and the source ZIP into .\dist
# Needs: Rust (GNU toolchain) with the llvm-tools component. The C# compiler is part of Windows.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
# Windows paths are limited to 260 characters, so the build folder should have a short path.
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $env:TEMP 'qzi' }
$target = $env:CARGO_TARGET_DIR
$version = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "(.+?)"').Groups[1].Value

# The windows crates need a dlltool; llvm-ar is the same program under another name.
$dlltool = "$env:USERPROFILE\.cargo\bin\dlltool.exe"
if (-not (Test-Path $dlltool)) {
    Copy-Item (Join-Path (rustc --print sysroot) 'lib\rustlib\x86_64-pc-windows-gnu\bin\llvm-ar.exe') $dlltool
}
# Keeps the Windows user name of whoever builds this out of the program.
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=~"
cargo build --release --locked
if ($LASTEXITCODE) { throw 'The launcher could not be compiled.' }

New-Item -ItemType Directory -Force dist\portable | Out-Null
Copy-Item "$target\release\qzi-minecraft.exe" 'dist\portable\QZI Launcher.exe'
Copy-Item (Get-ChildItem "$target\release\build\webview2-com-sys" -Recurse -Filter WebView2Loader.dll | Where-Object FullName -like '*\x64\*' | Select-Object -First 1).FullName dist\portable

$const = Join-Path $target 'version.cs'
"static partial class Setup { public const string Version = `"$version`"; }" | Set-Content $const -Encoding UTF8
$setup = "dist\QZI-Launcher-Setup-$version.exe"
& "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:winexe /platform:anycpu /optimize "/out:$setup" /win32icon:assets\icon.ico /win32manifest:installer\setup.manifest `
    /r:System.Windows.Forms.dll /r:System.Drawing.dll /r:Microsoft.CSharp.dll /r:System.Core.dll /r:System.Web.Extensions.dll `
    "/res:dist\portable\QZI Launcher.exe,QZI Launcher.exe" "/res:dist\portable\WebView2Loader.dll,WebView2Loader.dll" "/res:assets\icon-256.png,icon.png" installer\Setup.cs $const
if ($LASTEXITCODE) { throw 'The installer could not be compiled.' }

# Example of the file that Settings > About > Update address expects.
$file = Get-Item $setup
[ordered]@{ version = $version; url = "https://example.com/$($file.Name)"; sha512 = (Get-FileHash $file -Algorithm SHA512).Hash.ToLower(); size = $file.Length; notes = 'What changed'; announcements = @() } |
    ConvertTo-Json | Set-Content dist\update-manifest-example.json -Encoding UTF8

$zip = "dist\QZI-Launcher-$version-source.zip"
$stage = Join-Path $target "source\qzi-minecraft"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory $stage | Out-Null
Copy-Item src, ui, assets, installer, tools, .cargo, build.rs, build.ps1, Cargo.toml, Cargo.lock, README.md, CHANGELOG.md $stage -Recurse
if (Test-Path $zip) { Remove-Item $zip }
Add-Type -AssemblyName System.IO.Compression.FileSystem
[IO.Compression.ZipFile]::CreateFromDirectory((Split-Path $stage), (Join-Path $PWD $zip))
Get-ChildItem dist -File | Select-Object Name, Length
