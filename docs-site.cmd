@echo off
setlocal
rem Opens the project documentation as a local web site (search + navigation).
rem First run takes a few minutes: it creates .tmp\docs-site\venv and installs mkdocs.
chcp 65001 >nul
cd /d "%~dp0"
rem Pick a real Python: the WindowsApps alias comes first on PATH and may open the Store instead.
set "PY="
for /f "delims=" %%i in ('where python 2^>nul') do (
  if not defined PY echo %%i | findstr /i /c:"WindowsApps" >nul || set "PY=%%i"
)
if not defined PY set "PY=py"
"%PY%" scripts\docs_site.py serve
if errorlevel 1 pause
