# Called by the Windows reader adapter with the volume GUID resolved from the selected mount.
function Get-ReaderVolumes {
    @(Get-CimInstance -ClassName Win32_Volume -OperationTimeoutSec 5 -ErrorAction Stop)
}
function Request-ReaderEject($Drive) {
    $shell = New-Object -ComObject Shell.Application -ErrorAction Stop
    $item = $shell.Namespace(17).ParseName($Drive)
    if (!$item -or $item.Path -ne ($Drive + '\')) { throw 'The selected reader is no longer mounted at this drive.' }
    $eject = @($item.Verbs() | Where-Object { $_.Name.Replace('&', '') -eq 'Eject' })
    if ($eject.Count -eq 1) { $eject[0].DoIt() }
    else { $item.InvokeVerb('Eject') }
}
function Invoke-ReaderEject($Drive, $Volume, $Attempts = 30) {
    $ErrorActionPreference = 'Stop'
    $before = @(Get-ReaderVolumes)
    $target = @($before | Where-Object { $_.DeviceID -eq $Volume })
    if ($Drive -notmatch '^[A-Z]:$' -or $target.Count -ne 1 -or $target[0].DriveLetter -ne $Drive -or $target[0].DriveType -ne 2) {
        throw 'The removable reader volume changed. Refresh My Reader and try again.'
    }
    Request-ReaderEject $Drive
    $absent = 0
    for ($i = 0; $i -lt $Attempts; $i++) {
        Start-Sleep -Milliseconds 750
        $volumes = @(Get-ReaderVolumes)
        if (!$volumes.Count) { throw 'Windows volume discovery is unavailable. Safe removal could not be confirmed.' }
        if (@($volumes | Where-Object { $_.DeviceID -eq $Volume }).Count) { $absent = 0 }
        else { $absent++ }
        if ($absent -eq 2) { return 'RELEASED' }
    }
    throw 'Windows is still using this reader. Close open files and try Eject again.'
}
