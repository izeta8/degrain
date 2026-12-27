@echo off
rem Compila Degrain y deja la version nueva en dist\Degrain.exe. Se puede usar con Degrain abierto.
setlocal
cd /d "%~dp0"

where cargo >nul 2>nul
if errorlevel 1 (
  echo Falta Rust. Instalalo desde https://rustup.rs y vuelve a probar.
  goto fallo
)

echo Actualizando Degrain...
cargo build --release
if errorlevel 1 goto fallo

if not exist dist mkdir dist
del /q "dist\Degrain.old.exe" >nul 2>nul
if exist "dist\Degrain.exe" ren "dist\Degrain.exe" "Degrain.old.exe"
if errorlevel 1 (
  echo Cierra Degrain y vuelve a probar.
  goto fallo
)
copy /y "target\release\degrain.exe" "dist\Degrain.exe" >nul
if errorlevel 1 (
  ren "dist\Degrain.old.exe" "Degrain.exe"
  goto fallo
)
del /q "dist\Degrain.old.exe" >nul 2>nul

powershell -NoProfile -Command "$s=(New-Object -ComObject WScript.Shell).CreateShortcut([Environment]::GetFolderPath('Programs')+'\Degrain.lnk'); $s.TargetPath=(Resolve-Path 'dist\Degrain.exe').Path; $s.Save()"

echo.
echo Listo. Abre Degrain desde el menu Inicio.
echo Si ya lo tenias abierto, cierralo y vuelve a abrirlo.
if not "%~1"=="/q" pause
exit /b 0

:fallo
echo.
echo No se ha actualizado. La version anterior sigue como estaba.
if not "%~1"=="/q" pause
exit /b 1
