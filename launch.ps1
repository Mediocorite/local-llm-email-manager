# launch.ps1
# This script launches both the Local LLM Email Manager Backend and Frontend simultaneously.

Write-Host "Initializing Local LLM Email Manager..." -ForegroundColor Cyan

$RootDir = Get-Location

# 1. Start Backend
$BackendScript = {
    param($Root)
    Set-Location -Path "$Root\backend"
    
    # Check for venv
    if (!(Test-Path "venv")) {
        Write-Host "Initial Setup: Creating Python Virtual Environment..." -ForegroundColor Yellow
        python -m venv venv
    }
    
    # Activate venv
    . .\venv\Scripts\Activate.ps1
    
    Write-Host "Starting Python FastAPI Server..." -ForegroundColor Green
    uvicorn main:app --reload
}

# Launch backend in a floating detached PowerShell window
Start-Process powershell -ArgumentList "-NoExit", "-Command", "& {$BackendScript} '$RootDir'"

# 2. Start Frontend
$FrontendScript = {
    param($Root)
    Set-Location -Path "$Root\frontend"
    
    if (!(Test-Path "node_modules")) {
        Write-Host "Initial Setup: Installing Node Modules..." -ForegroundColor Yellow
        npm install
    }
    
    Write-Host "Starting Vite UI Server..." -ForegroundColor Green
    npm run dev
}

# Launch frontend in a floating detached PowerShell window
Start-Process powershell -ArgumentList "-NoExit", "-Command", "& {$FrontendScript} '$RootDir'"

Write-Host "Both servers are booting up in separate terminals!" -ForegroundColor Green
Write-Host "The Vite window will display the Localhost URL to open your application." -ForegroundColor Gray
