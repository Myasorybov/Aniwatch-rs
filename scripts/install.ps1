<#
.SYNOPSIS
    Установка Aniwatch-rs (десктопный клиент) для Windows.

.DESCRIPTION
    Поддерживает установку готового релиза с GitHub (по умолчанию) и сборку
    актуальной git-версии из исходников через cargo.

.EXAMPLE
    # Последний релиз
    irm https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.ps1 | iex

.EXAMPLE
    # Конкретный релиз
    & ([scriptblock]::Create((irm https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.ps1))) -Version v0.1.3

.EXAMPLE
    # Сборка git-версии из исходников
    & ([scriptblock]::Create((irm https://raw.githubusercontent.com/Myasorybov/Aniwatch-rs/master/scripts/install.ps1))) -Mode Git
#>
[CmdletBinding()]
param(
    [ValidateSet('Release', 'Git')]
    [string]$Mode = 'Release',

    [string]$Version = '',

    [string]$Ref = '',

    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\Aniwatch'),

    [switch]$WithEmbeddedMpv,

    [switch]$NoPathUpdate,

    [switch]$NoShortcut,

    [switch]$Uninstall,

    [switch]$Help
)

$ErrorActionPreference = 'Stop'
$Repo = if ($env:ANIWATCH_REPO) { $env:ANIWATCH_REPO } else { 'Myasorybov/Aniwatch-rs' }

if ($Help) {
    Get-Help $MyInvocation.MyCommand.Path -Detailed
    return
}

try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch {
    # Игнорируем на платформах, где TLS управляется системой
}

$ExeDest = Join-Path $InstallDir 'aniwatch-desktop.exe'
$IconDest = Join-Path $InstallDir 'aniwatch.ico'
$ShortcutPath = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Aniwatch.lnk'

function Write-Info {
    param([string]$Message)
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Normalize-Tag {
    param([string]$Raw)
    if ($Raw.StartsWith('v')) { return $Raw }
    return "v$Raw"
}

if ($Uninstall) {
    Write-Info 'Удаление Aniwatch-rs...'
    if (Test-Path $ExeDest) {
        Remove-Item -Force $ExeDest
    }
    if (Test-Path $IconDest) {
        Remove-Item -Force $IconDest
    }
    if (Test-Path $ShortcutPath) {
        Remove-Item -Force $ShortcutPath
    }
    Write-Info "Удалено из $InstallDir"
    return
}

if ($Version -and $Mode -eq 'Release') {
    $Mode = 'Release'
}

$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("aniwatch-install-" + [System.Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $TempDir -Force | Out-Null

try {
    $ExeSrc = $null

    if ($Mode -eq 'Release') {
        if ([string]::IsNullOrWhiteSpace($Version)) {
            Write-Info "Получение последнего релиза $Repo..."
            $headers = @{
                'Accept'     = 'application/vnd.github+json'
                'User-Agent' = 'aniwatch-installer'
            }
            $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers $headers
            $Tag = $release.tag_name
            if ([string]::IsNullOrWhiteSpace($Tag)) {
                throw 'Не удалось определить тег последнего релиза.'
            }
        } else {
            $Tag = Normalize-Tag $Version
        }

        $Asset = "aniwatch-$Tag-windows-x86_64.zip"
        $DownloadUrl = "https://github.com/$Repo/releases/download/$Tag/$Asset"
        $ZipPath = Join-Path $TempDir $Asset

        Write-Info "Скачивание $Asset..."
        Invoke-WebRequest -Uri $DownloadUrl -OutFile $ZipPath -UseBasicParsing

        Write-Info 'Распаковка архива...'
        $ExtractDir = Join-Path $TempDir 'extract'
        Expand-Archive -Path $ZipPath -DestinationPath $ExtractDir -Force

        $Found = Get-ChildItem -Path $ExtractDir -Filter 'aniwatch-desktop.exe' -Recurse | Select-Object -First 1
        if (-not $Found) {
            throw "В архиве $Asset не найден aniwatch-desktop.exe"
        }
        $ExeSrc = $Found.FullName
    } else {
        if (-not (Get-Command git -ErrorAction SilentlyContinue)) {
            throw 'Для режима Git требуется установленный git.'
        }
        if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
            throw 'Для режима Git требуется установленный Rust/Cargo (https://rustup.rs).'
        }

        $SrcDir = Join-Path $TempDir 'Aniwatch-rs'
        $RepoUrl = "https://github.com/$Repo.git"

        if (-not [string]::IsNullOrWhiteSpace($Ref)) {
            Write-Info "Клонирование $RepoUrl ($Ref)..."
            & git clone --depth 1 --branch $Ref $RepoUrl $SrcDir
            if ($LASTEXITCODE -ne 0) {
                New-Item -ItemType Directory -Path $SrcDir -Force | Out-Null
                & git -C $SrcDir init -q
                & git -C $SrcDir remote add origin $RepoUrl
                & git -C $SrcDir fetch --depth 1 origin $Ref
                if ($LASTEXITCODE -ne 0) { throw "Не удалось получить ref: $Ref" }
                & git -C $SrcDir checkout -q FETCH_HEAD
            }
        } else {
            Write-Info "Клонирование $RepoUrl..."
            & git clone --depth 1 $RepoUrl $SrcDir
            if ($LASTEXITCODE -ne 0) { throw 'Ошибка при клонировании репозитория.' }
        }

        $CargoArgs = @('build', '--release', '-p', 'aniwatch-desktop')
        if (-not $WithEmbeddedMpv) {
            $CargoArgs += '--no-default-features'
            Write-Info 'Сборка для внешнего mpv (--no-default-features)...'
        } else {
            Write-Info 'Сборка со встроенным libmpv...'
        }

        Push-Location $SrcDir
        try {
            & cargo @CargoArgs
            if ($LASTEXITCODE -ne 0) { throw 'Сборка cargo завершилась с ошибкой.' }
        } finally {
            Pop-Location
        }

        $ExeSrc = Join-Path $SrcDir 'target\release\aniwatch-desktop.exe'
        if (-not (Test-Path $ExeSrc)) {
            throw "Бинарник не найден после сборки: $ExeSrc"
        }
    }

    Write-Info "Установка в $ExeDest..."
    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    Copy-Item -Path $ExeSrc -Destination $ExeDest -Force

    $IconInstalled = $false
    if ($Mode -eq 'Git') {
        $RepoIcon = Join-Path $SrcDir 'assets\icon.ico'
        if (Test-Path $RepoIcon) {
            Copy-Item -Path $RepoIcon -Destination $IconDest -Force
            $IconInstalled = $true
        }
    } else {
        $FoundIcon = Get-ChildItem -Path $ExtractDir -Filter 'icon.ico' -Recurse | Select-Object -First 1
        if ($FoundIcon) {
            Copy-Item -Path $FoundIcon.FullName -Destination $IconDest -Force
            $IconInstalled = $true
        } else {
            try {
                Invoke-WebRequest -Uri "https://raw.githubusercontent.com/$Repo/master/assets/icon.ico" -OutFile $IconDest -UseBasicParsing
                $IconInstalled = Test-Path $IconDest
            } catch {
                Write-Warning "Не удалось скачать иконку aniwatch.ico: $($_.Exception.Message)"
            }
        }
    }

    if (-not $NoPathUpdate) {
        $UserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $PathParts = @()
        if ($UserPath) {
            $PathParts = $UserPath -split ';' | Where-Object { $_ -ne '' }
        }
        $AlreadyInPath = $PathParts | Where-Object { $_.TrimEnd('\') -ieq $InstallDir.TrimEnd('\') }
        if (-not $AlreadyInPath) {
            $NewPath = if ($UserPath) { "$UserPath;$InstallDir" } else { $InstallDir }
            [Environment]::SetEnvironmentVariable('Path', $NewPath, 'User')
            Write-Info "Добавлено в пользовательский PATH: $InstallDir (перезапустите терминал)"
        }
    }

    if (-not $NoShortcut) {
        try {
            $ShortcutDir = Split-Path -Parent $ShortcutPath
            New-Item -ItemType Directory -Path $ShortcutDir -Force | Out-Null
            $WshShell = New-Object -ComObject WScript.Shell
            $Shortcut = $WshShell.CreateShortcut($ShortcutPath)
            $Shortcut.TargetPath = $ExeDest
            $Shortcut.WorkingDirectory = $InstallDir
            $Shortcut.Description = 'Aniwatch-rs'
            if ($IconInstalled -and (Test-Path $IconDest)) {
                $Shortcut.IconLocation = "$IconDest,0"
            }
            $Shortcut.Save()
            Write-Info "Создан ярлык меню Пуск: $ShortcutPath"
        } catch {
            Write-Warning "Не удалось создать ярлык меню Пуск: $($_.Exception.Message)"
        }
    }

    $HasMpv = (Get-Command mpv -ErrorAction SilentlyContinue) -or (Test-Path (Join-Path $InstallDir 'mpv.exe'))
    if (-not $HasMpv -and -not $WithEmbeddedMpv) {
        Write-Warning "mpv.exe не найден в PATH и рядом с $ExeDest. Для воспроизведения видео установите mpv (например: winget install mpv.net или choco install mpv) либо положите mpv.exe рядом с aniwatch-desktop.exe."
    }

    Write-Info "Готово! Запуск: $ExeDest"
} finally {
    if (Test-Path $TempDir) {
        Remove-Item -Path $TempDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
