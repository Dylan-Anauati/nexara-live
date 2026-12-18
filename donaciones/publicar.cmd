@echo off
chcp 65001 >nul
title Donaciones de NEXARA
if not exist "%~dp0worker.js" (
  echo Primero extrae todo el .zip en una carpeta y abre este archivo desde ahí.
  pause
  exit /b 1
)
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0preparar.ps1"
pause
