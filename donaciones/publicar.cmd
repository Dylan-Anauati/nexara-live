@echo off
chcp 65001 >nul
title Donaciones de NEXARA
where node >nul 2>nul || (echo Falta Node.js: https://nodejs.org & pause & exit /b 1)
node "%~dp0publicar.mjs"
pause
