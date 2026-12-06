@echo off
rem Runs sglang-test.sh in WSL from this folder. Example: sglang-test all
wsl.exe --cd "%~dp0." -- bash ./sglang-test.sh %*
