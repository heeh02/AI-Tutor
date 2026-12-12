@echo off
setlocal
pushd "%~dp0" || exit /b 1
where py.exe >nul 2>&1
if errorlevel 1 goto usepython
py -3 "scripts\senior-teacher-session.py" --root "." manage
goto done
:usepython
python "scripts\senior-teacher-session.py" --root "." manage
:done
set "parentResult=%errorlevel%"
popd
if not "%parentResult%"=="0" pause
exit /b %parentResult%
