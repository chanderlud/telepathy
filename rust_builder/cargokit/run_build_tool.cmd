@echo off
setlocal

setlocal ENABLEDELAYEDEXPANSION

SET BASEDIR=%~dp0

if not exist "%CARGOKIT_TOOL_TEMP_DIR%" (
    mkdir "%CARGOKIT_TOOL_TEMP_DIR%"
)
cd /D "%CARGOKIT_TOOL_TEMP_DIR%"

SET BUILD_TOOL_PKG_DIR=%BASEDIR%build_tool
SET DART=%FLUTTER_ROOT%\bin\cache\dart-sdk\bin\dart
REM The tool names this script as the linker for Android, and its copy cannot find it.
SET CARGOKIT_DIR=%BASEDIR%

SET PRECOMPILED=bin\build_tool.dill

REM To detect changes in package we compare output of DIR /s (recursive)
set PREV_PACKAGE_INFO=.dart_tool\package_info.prev
set CUR_PACKAGE_INFO=.dart_tool\package_info.cur

DIR "%BUILD_TOOL_PKG_DIR%" /s > "%CUR_PACKAGE_INFO%_orig"

REM Last line in dir output is free space on harddrive. That is bound to
REM change between invocation so we need to remove it
(
    Set "Line="
    For /F "UseBackQ Delims=" %%A In ("%CUR_PACKAGE_INFO%_orig") Do (
        SetLocal EnableDelayedExpansion
        If Defined Line Echo !Line!
        EndLocal
        Set "Line=%%A")
) >"%CUR_PACKAGE_INFO%"
DEL "%CUR_PACKAGE_INFO%_orig"

REM Compare current directory listing with previous
FC /B "%CUR_PACKAGE_INFO%" "%PREV_PACKAGE_INFO%" > nul 2>&1

If %ERRORLEVEL% neq 0 (
    REM Changed - copy current to previous and remove precompiled kernel
    if exist "%PREV_PACKAGE_INFO%" (
        DEL "%PREV_PACKAGE_INFO%"
    )
    MOVE /Y "%CUR_PACKAGE_INFO%" "%PREV_PACKAGE_INFO%"
    if exist "%PRECOMPILED%" (
        DEL "%PRECOMPILED%"
    )
)

REM There is no CUR_PACKAGE_INFO it was renamed in previous step to %PREV_PACKAGE_INFO%
REM which means  we need to do pub get and precompile
if not exist "%PRECOMPILED%" (
    echo Running pub get in "%cd%"
    call :compile_build_tool
    if errorlevel 1 exit /b 1
)

"%DART%" "%PRECOMPILED%" %*

REM 253 means invalid snapshot version.
If %ERRORLEVEL% equ 253 (
    call :compile_build_tool
    if errorlevel 1 exit /b 1
    "%DART%" "%PRECOMPILED%" %*
)
exit /b %ERRORLEVEL%

REM Copies Cargokit's build_tool package here, so that Pub resolves it with the
REM committed pubspec.lock and the Cargokit folder gets no .dart_tool.
:compile_build_tool
copy /Y "%BUILD_TOOL_PKG_DIR%\pubspec.*" . >nul
if errorlevel 1 exit /b 1
xcopy /E /I /Q /Y "%BUILD_TOOL_PKG_DIR%\bin" bin >nul
if errorlevel 1 exit /b 1
xcopy /E /I /Q /Y "%BUILD_TOOL_PKG_DIR%\lib" lib >nul
if errorlevel 1 exit /b 1
"%DART%" pub get --enforce-lockfile
if errorlevel 1 exit /b 1
"%DART%" compile kernel bin/build_tool.dart
exit /b %ERRORLEVEL%
