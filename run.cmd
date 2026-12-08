@echo off
rem Launcher for FastTracker. The real work is in run.ps1,
rem which picks up the token from ~/.yandex/tracker.token.
setlocal
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0run.ps1"
