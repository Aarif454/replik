# Compare l'effet des enregistreurs sur un jeu, sans rien lancer ni fermer chez Medal.
# Chaque phase attend que le jeu soit au premier plan. Phases : medal, rien, replik.
param([string]$Jeu = 'gmod', [int]$Secondes = 60, [string[]]$Phases = @('medal','rien1','replik1','rien2','replik2'),
      [string]$Replik, [string]$Sortie, [int]$AttenteMax = 25)
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$Phases = $Phases -split ','
$presentmon = 'C:\Program Files\AMD\CNext\CNext\PresentMon-x64.exe'
Add-Type 'using System;using System.Runtime.InteropServices;public class Ecran{[DllImport("user32.dll")]static extern IntPtr GetForegroundWindow();[DllImport("user32.dll")]static extern uint GetWindowThreadProcessId(IntPtr h,out uint p);public static uint Pid(){uint p;GetWindowThreadProcessId(GetForegroundWindow(),out p);return p;}}'
$debut = New-Object Media.SoundPlayer 'C:\Windows\Media\Windows Notify System Generic.wav'
$fin = New-Object Media.SoundPlayer 'C:\Windows\Media\tada.wav'
function Get-Devant { (Get-Process -Id ([Ecran]::Pid()) -EA 0).Name -eq $Jeu }
function Get-Conso($nom) { $p = @(Get-Process $nom -EA 0); [pscustomobject]@{ Ram = ($p | Measure-Object WorkingSet64 -Sum).Sum / 1MB; Cpu = ($p | Measure-Object CPU -Sum).Sum } }
function Get-Autres($nom) { $t = @{}; Get-Process | Where-Object { $_.Name -ne $Jeu -and $_.Name -notin $nom -and $null -ne $_.CPU } | ForEach-Object { $t["$($_.Name) $($_.Id)"] = $_.CPU }; $t }
$limite = (Get-Date).AddMinutes($AttenteMax)
foreach ($phase in $Phases) {
  $medal = $phase -like 'medal*'; $avecReplik = $phase -like 'replik*'; $proc = $null
  for ($essai = 0; $essai -lt 4; $essai++) {
    $n = 0; $delai = if ($medal) { 15 } else { 6 }
    while ($n -lt $delai) {
      if ((Get-Date) -gt $limite) { "ABANDON avant $phase"; if ($proc) { Stop-Process -Id $proc.Id -EA 0 }; exit 2 }
      if ((Get-Devant) -and ([bool](Get-Process MedalEncoder -EA 0) -eq $medal)) { $n++ } else { $n = 0 }
      Start-Sleep 1 }
    if ($avecReplik -and -not $proc) {
      $proc = Start-Process $Replik -ArgumentList "--jeu $Jeu --micro 0 --dossier `"$Sortie`" --clip-apres $($Secondes + 12)" -PassThru -WindowStyle Hidden
      Start-Sleep 8 }
    $csv = Join-Path $Sortie "$phase.csv"; Remove-Item $csv -EA 0
    $nom = if ($medal) { @('Medal','MedalEncoder') } else { 'replik' }
    $a = Get-Conso $nom; $avant = Get-Autres $nom; $debut.Play()
    Start-Process $presentmon -ArgumentList "--process_name $Jeu.exe --timed $Secondes --terminate_after_timed --session_name Replik --no_console_stats --output_file `"$csv`"" -Wait -WindowStyle Hidden
    $b = Get-Conso $nom; $apres = Get-Autres $nom
    if ((Get-Devant) -and (Test-Path $csv)) { break }
    "$phase : jeu quitte pendant la mesure, on recommence" }
  '{0} : {1:N0} Mo de RAM, {2:N1} % d''un coeur' -f $phase, $b.Ram, (($b.Cpu - $a.Cpu) / $Secondes * 100)
  $charge = $apres.Keys | Where-Object { $avant.ContainsKey($_) } | ForEach-Object { [pscustomobject]@{ Nom = $_; Pct = ($apres[$_] - $avant[$_]) / $Secondes * 100 } } | Sort-Object Pct -Descending
  '  autres programmes : {0:N0} % d''un coeur ({1})' -f ($charge | Measure-Object Pct -Sum).Sum, (($charge | Select-Object -First 4 | ForEach-Object { '{0} {1:N0}' -f $_.Nom, $_.Pct }) -join ', ')
  if ($proc) { Start-Sleep 7; Stop-Process -Id $proc.Id -EA 0; Get-Content "$env:LOCALAPPDATA\Replik\replik.log" }
  $fin.Play(); Start-Sleep 3 }
'FINI'
