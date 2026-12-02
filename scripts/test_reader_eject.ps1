# Exercise the production eject state machine using disposable Windows volume observations.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../crates/okuu-readers/src/eject.ps1')
$pc = [pscustomobject]@{ DeviceID='pc'; DriveLetter='C:'; DriveType=3 }
$reader = [pscustomobject]@{ DeviceID='reader'; DriveLetter='Q:'; DriveType=2 }
$reused = [pscustomobject]@{ DeviceID='different'; DriveLetter='Q:'; DriveType=2 }
$moved = [pscustomobject]@{ DeviceID='reader'; DriveLetter='R:'; DriveType=2 }
$fixed = [pscustomobject]@{ DeviceID='reader'; DriveLetter='Q:'; DriveType=3 }
function Start-Sleep($Milliseconds) {}
function Get-ReaderVolumes {
    $observation = $script:samples.Dequeue()
    switch ($observation) {
        'mounted' { return @($pc,$reader) }
        'released' { return @($pc) }
        'reused' { return @($pc,$reused) }
        'moved' { return @($pc,$moved) }
        'fixed' { return @($pc,$fixed) }
        'empty' { return @() }
        default { throw 'Enumeration failed.' }
    }
}
function Request-ReaderEject($Drive) {
    if ($Drive -ne 'Q:') { throw 'Wrong drive requested.' }
    $script:requests++
}
function Check-Removal($Name, [string[]]$States, $ExpectedRelease, $ExpectedRequests) {
    $script:samples = [System.Collections.Generic.Queue[string]]::new()
    foreach ($s in $States) { $script:samples.Enqueue($s) }
    $script:requests=0
    $released=$false
    try { $released = ((Invoke-ReaderEject 'Q:' 'reader' ($States.Count-1)) -eq 'RELEASED') }
    catch { if ($ExpectedRelease) { throw } }
    if ($released -ne $ExpectedRelease -or $script:requests -ne $ExpectedRequests -or $script:samples.Count -ne 0) {
        throw "Failed eject regression: $Name"
    }
    Write-Output "Passed $Name"
}
Check-Removal 'confirmed removal' @('mounted','mounted','released','released') $true 1
Check-Removal 'transient disappearance' @('mounted','released','mounted','released','released') $true 1
Check-Removal 'Windows veto' @('mounted','mounted','mounted') $false 1
Check-Removal 'drive letter reused after release' @('mounted','reused','reused') $true 1
Check-Removal 'same volume mounted elsewhere' @('mounted','moved','moved') $false 1
Check-Removal 'different identity before request' @('reused') $false 0
Check-Removal 'fixed disk' @('fixed') $false 0
Check-Removal 'failed enumeration' @('mounted','error') $false 1
Check-Removal 'empty enumeration' @('mounted','empty') $false 1
