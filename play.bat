@echo off
rem Launch the EmblemWeave web build hidden (no console window to pause on QuickEdit Select).
rem Usage: double-click play.bat, or run play.bat with flags such as -AutoStart.
start "" powershell -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "%~dp0web\c1\play_emblemweave.ps1" %*
