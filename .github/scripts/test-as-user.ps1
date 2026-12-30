# 관리자 권한이 없는 사용자로 테스트를 돌린다.
#
# GitHub의 Windows 러너는 모든 프로세스가 관리자 권한으로 올라가 있다. 그런 프로세스에서 zacosh는
# root로 시작하므로, 보통 사용자에서 출발하는 테스트(권한 검사, sudo 등)가 뜻을 잃는다. 그래서 테스트
# 실행 파일을 먼저 만들어 두고(이 스크립트를 부르기 전의 `cargo test --no-run`), 실행은 방금 만든
# 보통 사용자로 한다.
$ErrorActionPreference = 'Stop'

$user = 'zacotest'
$chars = (48..57) + (65..90) + (97..122) | Get-Random -Count 28 | ForEach-Object { [char]$_ }
$password = (-join $chars) + 'aZ9!'
$secure = ConvertTo-SecureString $password -AsPlainText -Force
New-LocalUser -Name $user -Password $secure -PasswordNeverExpires | Out-Null

$workspace = $env:GITHUB_WORKSPACE
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }

# 새 사용자가 소스와 빌드 결과, Rust 도구 모음을 쓸 수 있게 한다.
icacls $env:USERPROFILE /grant "${user}:(RX)" /Q | Out-Null
foreach ($folder in @($workspace, $cargoHome, $rustupHome)) {
    icacls $folder /grant "${user}:(OI)(CI)M" /T /Q | Out-Null
}

$profile = Join-Path (Split-Path $env:USERPROFILE) $user
$out = Join-Path $workspace 'test-output.txt'
$code = Join-Path $workspace 'test-exit-code.txt'
$script = Join-Path $workspace 'test-as-user.cmd'
@"
@echo off
rem 환경 변수는 러너 계정의 것을 물려받는다. 이 사용자의 폴더로 바꾼다.
set USERNAME=$user
set USERPROFILE=$profile
set HOMEDRIVE=$($profile.Substring(0, 2))
set HOMEPATH=$($profile.Substring(2))
set LOCALAPPDATA=$profile\AppData\Local
set APPDATA=$profile\AppData\Roaming
set TEMP=$profile\AppData\Local\Temp
set TMP=$profile\AppData\Local\Temp
if not exist "%TEMP%" mkdir "%TEMP%"
set CARGO_HOME=$cargoHome
set RUSTUP_HOME=$rustupHome
set PATH=$cargoHome\bin;%PATH%
cd /d "$workspace"
whoami > "$out" 2>&1
echo %USERPROFILE% %TEMP% >> "$out"
rem 이 프로세스에는 콘솔이 없다. 표준 입력을 NUL로 이어 준다.
cargo test --workspace --no-fail-fast < NUL >> "$out" 2>&1
echo %ERRORLEVEL% > "$code"
"@ | Set-Content -Path $script -Encoding ascii
'' | Set-Content $out
icacls $out /grant "${user}:M" /Q | Out-Null

$credential = [pscredential]::new("$env:COMPUTERNAME\$user", $secure)
Start-Process -FilePath "$env:SystemRoot\System32\cmd.exe" -ArgumentList '/c', "`"$script`"" `
    -Credential $credential -LoadUserProfile -WorkingDirectory $workspace -Wait

Get-Content $out
if (-not (Test-Path $code)) {
    Write-Error 'the tests did not run to the end'
}
$status = [int](Get-Content $code).Trim()
if ($status -ne 0) {
    Write-Error "cargo test exited with $status"
}
