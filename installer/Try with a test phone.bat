@echo off
REM Opens MyDesk and connects a simulated phone to it, so you can try a session without a real phone.
cd /d "%~dp0"
echo Starting MyDesk and a test phone. Close the MyDesk window to finish.
mydesk.exe --print-uri --config-dir "%TEMP%\mydesk-test-pc" | mydesk-fakehost.exe --name "Test Phone" --color 0 --max-seconds 3600
pause
