@echo off
setlocal
title Uzi Library

echo ========================================================
echo         Iniciando Uzi Library (Rust)
echo ========================================================
echo.

if not exist "target\release\uzilibrary.exe" (
    echo Compilando backend Rust ^(release^)...
    cargo build --release
)

if not exist "client\dist\index.html" (
    echo Compilando frontend para producao...
    pushd client
    call bun install && call bun run build
    popd
)

echo ========================================================
echo         Uzi Library pronta!
echo   - Local [este PC]:            http://localhost:8000
echo ========================================================
echo.
start "" http://localhost:8000
target\release\uzilibrary.exe --host 0.0.0.0 --port 8000
pause
