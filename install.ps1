# Installs the `rob` command on Windows:
#
#   irm https://raw.githubusercontent.com/ErwanHeschung/roblang/main/install.ps1 | iex
#
# $env:ROB_VERSION = "v0.1.0"   installs this version, not the last one
# $env:ROB_BIN = "C:\some\folder"  is where to put it

# All is in a function, so that nothing runs if the download of this script stops in the middle.
function Install-Rob {
    $ErrorActionPreference = "Stop"
    $ProgressPreference = "SilentlyContinue" # it makes the downloads very slow
    $releases = "https://github.com/ErwanHeschung/roblang/releases"
    $from = "$releases/latest/download"
    if ($env:ROB_VERSION) { $from = "$releases/download/$env:ROB_VERSION" }
    # The tests install a version that is not published.
    if ($env:ROB_FROM) { $from = $env:ROB_FROM }
    $bin = "$env:LOCALAPPDATA\Programs\rob"
    if ($env:ROB_BIN) { $bin = $env:ROB_BIN }

    # Windows on ARM also runs this version.
    $archive = "rob-x86_64-windows.tar.gz"
    $folder = Join-Path ([IO.Path]::GetTempPath()) "rob-$([Guid]::NewGuid())"
    New-Item -ItemType Directory $folder | Out-Null
    try {
        Write-Host "Downloading $from/$archive"
        $client = New-Object Net.WebClient
        foreach ($name in $archive, "$archive.sha256") {
            $client.DownloadFile("$from/$name", "$folder\$name")
        }
        $expected = (Get-Content "$folder\$archive.sha256" -Raw).Split(" ")[0]
        $found = (Get-FileHash "$folder\$archive" -Algorithm SHA256).Hash
        if ($found -ne $expected) { throw "the file is damaged: try again" }

        New-Item -ItemType Directory "$folder\files" | Out-Null
        & "$env:SystemRoot\System32\tar.exe" -xzf "$folder\$archive" -C "$folder\files"
        if ($LASTEXITCODE -ne 0) { throw "the file cannot be opened" }
        New-Item -ItemType Directory -Force $bin | Out-Null
        foreach ($file in Get-ChildItem "$folder\files") {
            $place = Join-Path $bin $file.Name
            # A file that is used cannot be written over, but it can have another name.
            if (Test-Path $place) {
                Remove-Item "$place.old" -Force -ErrorAction SilentlyContinue
                Move-Item $place "$place.old" -Force
            }
            Copy-Item $file.FullName $place
            Remove-Item "$place.old" -Force -ErrorAction SilentlyContinue
        }
    } finally {
        Remove-Item $folder -Recurse -Force -ErrorAction SilentlyContinue
    }
    $version = & "$bin\rob.exe" --version
    if ($LASTEXITCODE -ne 0) { throw "'$bin\rob.exe' does not run" }
    Write-Host "Installed $version in $bin"

    $path = [Environment]::GetEnvironmentVariable("Path", "User")
    if (($path -split ";") -notcontains $bin) {
        [Environment]::SetEnvironmentVariable("Path", "$bin;$path", "User")
        $env:Path = "$bin;$env:Path"
        Write-Host "Added it to your PATH: the terminals that are already open do not see it"
    }
    if (-not (Get-Command gcc -ErrorAction SilentlyContinue)) {
        Write-Host ""
        Write-Host "Rob needs the C compiler of MinGW to make programs. To install it:"
        Write-Host "    winget install BrechtSanders.WinLibs.POSIX.UCRT"
    }
    Write-Host ""
    Write-Host "To start: rob new hello; cd hello; rob run"
}

Install-Rob
