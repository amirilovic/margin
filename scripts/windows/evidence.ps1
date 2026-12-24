# Runs scenarios S1 to S7 and S10 on the Windows VM and writes results.json.
#
#   powershell -File evidence.ps1 -Root C:\margin-test -Out C:\margin-test\out
#
# Root holds Margin\margin.exe (the CI build without capture is not needed: the capture build
# does both jobs), Capture\margin.exe (the capture build), Margin\catalog\ (the extension
# archives) and Fake\margin-fake-agent.exe. run-on-vm.sh puts them there and starts this script
# through a scheduled task in the logged-in session, so windows and screenshots are real.
param(
    [Parameter(Mandatory)][string]$Root,
    [Parameter(Mandatory)][string]$Out,
    # A comma separated list of scenarios (S1, S2, S3, S4, S5, S7, S10) to run. Empty runs all of them.
    [string]$Only = ''
)
$ErrorActionPreference = 'Stop'
# A failure in one scenario is written down and the run goes on with the next.
trap { Add-Content (Join-Path $Out 'fatal.txt') ("$_ (line $($_.InvocationInfo.ScriptLineNumber))"); continue }
Add-Type -AssemblyName System.Drawing, System.Windows.Forms

$App = Join-Path $Root 'Margin\margin.exe'
$Capture = Join-Path $Root 'Capture\margin.exe'
$Work = Join-Path $Root 'work'
# The app keeps its sessions, chats and log in its own folder. A folder under the test root keeps
# the run away from the real one in %APPDATA%.
$env:MARGIN_HOME = Join-Path $Root 'home'
New-Item -ItemType Directory -Force $env:MARGIN_HOME | Out-Null
# The default extensions (Code, HTML, Markdown, Media) the way a package carries them.
$env:MARGIN_BUNDLED_EXTENSIONS_DIR = Join-Path $Root 'Margin\extensions'
$Log = Join-Path $env:MARGIN_HOME 'margin.log'
New-Item -ItemType Directory -Force $Out, $Work | Out-Null
$Results = [ordered]@{}

function Pass($id, $note) { $Results[$id] = [ordered]@{ result = 'pass'; note = $note }; Write-Host "$id pass: $note" }
function Fail($id, $note) { $Results[$id] = [ordered]@{ result = 'fail'; note = $note }; Write-Host "$id FAIL: $note" }

# The ids of the margin.exe processes this script started. It stops only those, never one by its
# name: a person may have Margin open in this session.
$Started = New-Object System.Collections.Generic.List[int]
function Want($name) { return (-not $Only) -or (($Only -split ',') -contains $name) }
function Track($process) { $Started.Add($process.Id); return $process }

function Stop-Margin {
    foreach ($id in $Started) {
        if (Get-Process -Id $id -ErrorAction SilentlyContinue) { & taskkill.exe /PID $id /T /F *> $null }
    }
    $Started.Clear()
    Start-Sleep -Seconds 1
}

# A running margin.exe is not ours: a second start would hand its file to that window, and the
# checks would read its state. Stop before touching anything.
if (Get-Process margin -ErrorAction SilentlyContinue) {
    $Results = [ordered]@{ abort = [ordered]@{ result = 'not run'; note = 'a margin.exe was already running; nothing was started or stopped' } }
    $Results | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $Out 'results.json') -Encoding UTF8
    Set-Content (Join-Path $Out 'done') 'done'
    exit 3
}

function Desktop-Shot($path) {
    $bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $bmp = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
}

# The number of distinct colours among a sample of the pixels: a blank or black image has one or two.
function Colours($path) {
    $bmp = [System.Drawing.Bitmap]::FromFile($path)
    $seen = New-Object 'System.Collections.Generic.HashSet[int]'
    for ($y = 0; $y -lt $bmp.Height; $y += 7) {
        for ($x = 0; $x -lt $bmp.Width; $x += 7) { [void]$seen.Add($bmp.GetPixel($x, $y).ToArgb()) }
    }
    $bmp.Dispose()
    return $seen.Count
}

function Pixel-Hash($path) {
    $bmp = [System.Drawing.Bitmap]::FromFile($path)
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Bmp)
    $bmp.Dispose()
    return [BitConverter]::ToString([System.Security.Cryptography.SHA256]::Create().ComputeHash($ms.ToArray()))
}

# Runs the capture build with these steps and waits for it to end (the steps end with quit).
function Run-Capture($name, $steps, [int]$timeout = 240, $extraEnv = @{}) {
    Stop-Margin
    # A scenario starts from an empty data folder, so the tabs of the one before do not come back.
    # S5 keeps the extensions it installed, and S7 needs the session it just left.
    if ($name -match '^s(2|3|4|10)$') { Remove-Item -Recurse -Force $env:MARGIN_HOME -ErrorAction SilentlyContinue; New-Item -ItemType Directory -Force $env:MARGIN_HOME | Out-Null }
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Capture
    $psi.UseShellExecute = $false
    $psi.EnvironmentVariables['MARGIN_CAPTURE'] = ($steps -join ';')
    foreach ($k in $extraEnv.Keys) { $psi.EnvironmentVariables[$k] = $extraEnv[$k] }
    $p = Track ([System.Diagnostics.Process]::Start($psi))
    if (-not $p.WaitForExit($timeout * 1000)) { & taskkill.exe /PID $p.Id /T /F *> $null; return $false }
    Copy-Item $Log (Join-Path $Out "$name.log") -ErrorAction SilentlyContinue
    return $true
}

function Shot($name) { return (Join-Path $Out "$name.png").Replace('\', '/') }

function Crlf-Only($path) {
    $b = [System.IO.File]::ReadAllBytes($path)
    for ($i = 0; $i -lt $b.Length; $i++) {
        if ($b[$i] -eq 10 -and ($i -eq 0 -or $b[$i - 1] -ne 13)) { return $false }
    }
    return $true
}

if (Want 'S1') {
# --- S1: the app starts in the logged-in session ---
Stop-Margin
if (Test-Path $Log) { Remove-Item $Log }
$p = Track (Start-Process $App -PassThru)
$window = $null
for ($i = 0; $i -lt 60; $i++) {
    Start-Sleep -Seconds 1
    $p.Refresh()
    if ($p.HasExited) { break }
    if ($p.MainWindowHandle -ne 0) { $window = $p.MainWindowTitle; break }
}
if ($null -eq $window) {
    Fail 'S1' "no window in 60 s (exited: $($p.HasExited), code: $(if ($p.HasExited) { $p.ExitCode }))"
} else {
    Start-Sleep -Seconds 10
    Desktop-Shot (Join-Path $Out 's1-desktop.png')
    Copy-Item $Log (Join-Path $Out 's1.log') -ErrorAction SilentlyContinue
    $adapter = if (Test-Path $Log) { (Select-String -Path $Log -Pattern 'adapter|Basic Render' | Select-Object -First 2 | ForEach-Object Line) -join ' / ' } else { 'no log' }
    if ($p.HasExited) { Fail 'S1' "the window opened and the process exited with $($p.ExitCode)" }
    elseif ((Colours (Join-Path $Out 's1-desktop.png')) -lt 8) { Fail 'S1' 'the desktop screenshot is blank' }
    else { Pass 'S1' "window '$window' alive after 10 s; $adapter" }
}

# --- S6: a second start opens the file in the running window ---
if ($null -ne $window -and -not $p.HasExited) {
    $b = Join-Path $Work 'b.md'
    [System.IO.File]::WriteAllText($b, "# Second start`r`nOpened by a second margin.exe.`r`n")
    $second = Track (Start-Process $App -ArgumentList "`"$b`"" -PassThru)
    if (-not $second.WaitForExit(30000)) { & taskkill.exe /PID $second.Id /T /F *> $null; Fail 'S6' 'the second process did not exit in 30 s' }
    else {
        Start-Sleep -Seconds 3
        Desktop-Shot (Join-Path $Out 's6-desktop.png')
        $count = ($Started | Where-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue } | Measure-Object).Count
        if ($second.ExitCode -ne 0) { Fail 'S6' "the second process exited with $($second.ExitCode)" }
        elseif ($count -ne 1) { Fail 'S6' "$count margin processes are running, expected 1" }
        else { Pass 'S6' 'the second start exited 0 and one window remains (see s6-desktop.png for the tab)' }
    }
} else { Fail 'S6' 'S1 did not leave a running window' }
Stop-Margin
}

if (Want 'S2') {
# --- S2: CRLF text files and a PNG ---
$files = @{
    md   = Join-Path $Work 'a.md'
    rs   = Join-Path $Work 'a.rs'
    html = Join-Path $Work 'a.html'
}
[System.IO.File]::WriteAllText($files.md, "# CRLF notes`r`n`r`nA line.`r`nAnother line.`r`n")
[System.IO.File]::WriteAllText($files.rs, "fn main() {`r`n    println!(`"hi`");`r`n}`r`n")
[System.IO.File]::WriteAllText($files.html, "<!doctype html>`r`n<html><body><h1>Hello</h1>`r`n<p>CRLF page.</p>`r`n</body></html>`r`n")
$png = Join-Path $Work 'a.png'
$bmp = New-Object System.Drawing.Bitmap 320, 200
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.Clear([System.Drawing.Color]::SteelBlue)
$g.FillEllipse([System.Drawing.Brushes]::Gold, 60, 40, 120, 120)
$bmp.Save($png, [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose(); $bmp.Dispose()
$before = @{}
foreach ($k in $files.Keys) { $before[$k] = (Get-FileHash $files[$k]).Hash }
$steps = @()
# The edit stays inside a line: Enter in a CRLF file is a separate question, and a typed newline
# is a bare LF. The HTML file's rendered page takes its time to start the first time, and its text
# is edited in the source view.
foreach ($k in 'md', 'rs', 'html') {
    $steps += "open:$($files[$k].Replace('\','/'))"
    if ($k -eq 'html') { $steps += 'wait:15000', "shot:$(Shot 's2-html-rendered')", 'action:source', 'wait:2000' } else { $steps += 'wait:4000' }
    $steps += "type:EDIT$k ", 'action:save', 'wait:800', "shot:$(Shot "s2-$k")"
}
$steps += "open:$($png.Replace('\','/'))", 'wait:2500', "shot:$(Shot 's2-png')", 'quit'
if (-not (Run-Capture 's2' $steps)) { Fail 'S2' 'the capture run did not finish in 240 s' }
else {
    $bad = @()
    foreach ($k in 'md', 'rs', 'html') {
        if ((Get-FileHash $files[$k]).Hash -eq $before[$k]) { $bad += "$k not saved" }
        elseif (-not (Crlf-Only $files[$k])) { $bad += "$k lost CRLF" }
        if (-not (Test-Path (Join-Path $Out "s2-$k.png")) -or (Colours (Join-Path $Out "s2-$k.png")) -lt 4) { $bad += "$k shot blank" }
    }
    if (-not (Test-Path (Join-Path $Out 's2-png.png')) -or (Colours (Join-Path $Out 's2-png.png')) -lt 4) { $bad += 'png shot blank' }
    if ($bad.Count) { Fail 'S2' ($bad -join '; ') } else { Pass 'S2' 'md, rs and html saved with CRLF; png drew' }
}
}

if (Want 'S3') {
# --- S3: a Mermaid diagram ---
$mm = Join-Path $Work 'diagram.md'
[System.IO.File]::WriteAllText($mm, "# Flow`r`n`r`n``````mermaid`r`nflowchart LR`r`n  A[Start] --> B{Choice}`r`n  B --> C[One]`r`n  B --> D[Two]`r`n``````r`n")
$steps = "open:$($mm.Replace('\','/'))", 'wait:40000', "shot:$(Shot 's3-mermaid')", 'quit'
if (-not (Run-Capture 's3' $steps)) { Fail 'S3' 'the capture run did not finish' }
elseif (Select-String -Path (Join-Path $Out 's3.log') -Pattern 'a diagram took longer than|diagram module failed' -Quiet) { Fail 'S3' 'the diagram did not draw in time (see s3.log)' }
elseif (-not (Select-String -Path (Join-Path $Out 's3.log') -Pattern 'markdown: a diagram drawn in' -Quiet)) { Fail 'S3' 'no diagram was drawn (see s3.log)' }
elseif ((Colours (Shot 's3-mermaid').Replace('/', '\')) -lt 6) { Fail 'S3' 'the shot looks blank' }
else { Pass 'S3' 'rendered view shot taken; the diagram needs a look in s3-mermaid.png' }
}

if (Want 'S4') {
# --- S4: the fake agent through a .cmd shim ---
$shim = Join-Path $Work 'shim'
New-Item -ItemType Directory -Force $shim | Out-Null
$fake = Join-Path $Root 'Fake\margin-fake-agent.exe'
Set-Content -Path (Join-Path $shim 'fake-agent.cmd') -Value "@echo off`r`n`"$fake`" %*" -Encoding ASCII
$doc = Join-Path $Work 'agent.md'
[System.IO.File]::WriteAllText($doc, "# Agent notes`r`n`r`nBody`r`n")
$steps = "open:$($doc.Replace('\','/'))", 'wait:2500', 'settings:chat', 'wait:800', 'addagent:fake|fake-agent.cmd||', 'sheetwait', 'wait:500', 'set:default_agent=fake', 'closesettings', 'wait:1500', 'prompt:add a summary heading', 'idle', 'wait:1000', "shot:$(Shot 's4-agent')", 'quit'
$oldPath = $env:PATH
$env:PATH = "$shim;$env:PATH"
$ok = Run-Capture 's4' $steps 300
$env:PATH = $oldPath
if (-not $ok) { Fail 'S4' 'the capture run did not finish in 300 s' }
elseif ((Get-Content $doc -Raw) -notmatch '## Summary') { Fail 'S4' 'the agent edit did not land in the file' }
else { Pass 'S4' 'the reply streamed (see s4-agent.png) and the edit landed in the file' }
}

if (Want 'S5') {
# --- S5: the five surface extensions ---
$catalog = Join-Path $Root 'Margin\catalog'
$samples = [ordered]@{
    wordcraft = 'document.docx'; gridcraft = 'sheet.xlsx'; deckcraft = 'deck.pptx'; figcraft = 'board.fig'; pdfcraft = 'doc.pdf'
}
foreach ($id in $samples.Keys) {
    $archive = Get-ChildItem $catalog -Filter "$id-*-windows-x64.tar.gz" -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $archive) { Fail "S5-$id" 'no windows-x64 archive in the catalog'; continue }
    $dir = Join-Path $Work "pkg-$id"
    New-Item -ItemType Directory -Force $dir | Out-Null
    & "$env:SystemRoot\System32\tar.exe" -xzf $archive.FullName -C $dir
    $template = Get-ChildItem (Join-Path $dir 'templates') -File -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($template) {
        $sample = Join-Path $Work $template.Name
        Copy-Item $template.FullName $sample -Force
    } elseif ($id -eq 'pdfcraft') {
        # PdfCraft ships no template. A one page PDF with a line of text.
        $sample = Join-Path $Work 'sample.pdf'
        $objs = @(
            '<< /Type /Catalog /Pages 2 0 R >>',
            '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
            '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>',
            $null,
            '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>')
        $stream = "BT /F1 24 Tf 72 700 Td (Margin PDF sample) Tj ET"
        $objs[3] = "<< /Length $($stream.Length) >>`nstream`n$stream`nendstream"
        $pdf = New-Object System.Text.StringBuilder
        [void]$pdf.Append("%PDF-1.4`n")
        $offsets = @()
        for ($n = 0; $n -lt $objs.Count; $n++) {
            $offsets += $pdf.Length
            [void]$pdf.Append("$($n + 1) 0 obj`n$($objs[$n])`nendobj`n")
        }
        $xref = $pdf.Length
        [void]$pdf.Append("xref`n0 $($objs.Count + 1)`n0000000000 65535 f `n")
        foreach ($o in $offsets) { [void]$pdf.Append(('{0:D10} 00000 n ' -f $o) + "`n") }
        [void]$pdf.Append("trailer`n<< /Size $($objs.Count + 1) /Root 1 0 R >>`nstartxref`n$xref`n%%EOF`n")
        [System.IO.File]::WriteAllText($sample, $pdf.ToString(), (New-Object System.Text.ASCIIEncoding))
    } else { Fail "S5-$id" 'the archive has no template to use as a sample'; continue }
    $hash0 = (Get-FileHash $sample).Hash
    $f = $sample.Replace('\', '/')
    $catalogUrl = 'file:///' + (Join-Path $catalog 'index.json').Replace('\', '/')
    # Click points are relative to the extension's view, not the window. What a person does in each editor: a click where the content is, then a key. A deck gets a new slide from
    # its ribbon (a capture key has no text, so typing is not an edit); a PDF is read, so the click zooms the page in and the
    # file, and the saved file only has to stay a PDF.
    $edit = switch ($id) {
        'deckcraft' { 'click:187,95', 'wait:800' }
        'pdfcraft' { 'wait:2000', 'click:1014,697', 'wait:700', 'click:1014,697' }
        default { 'click:500,300', 'key:a' }
    }
    $steps = @("catalog:$catalogUrl", 'wait:1500', "install:$id", 'iwait', "open:$f", 'bwait', "shot:$(Shot "s5-$id-1")") + $edit +
        @('wait:1500', "shot:$(Shot "s5-$id-2")", 'resize:1100,700', 'wait:2000', 'frame', "shot:$(Shot "s5-$id-3")", 'action:save', 'wait:3000', 'quit')
    if (-not (Run-Capture "s5-$id" $steps 420)) { Fail "S5-$id" 'the capture run did not finish in 420 s'; continue }
    $h = 1..3 | ForEach-Object { $s = Join-Path $Out "s5-$id-$_.png"; if (Test-Path $s) { Pixel-Hash $s } else { "missing$_" } }
    $problems = @()
    if ((1..3 | Where-Object { -not (Test-Path (Join-Path $Out "s5-$id-$_.png")) }).Count) { $problems += 'a shot is missing' }
    else {
        if ((Colours (Join-Path $Out "s5-$id-1.png")) -lt 6) { $problems += 'first draw is blank' }
        if ($h[0] -eq $h[1]) { $problems += 'a key and click changed nothing' }
        if ($h[1] -eq $h[2]) { $problems += 'the resize changed nothing' }
    }
    if ($id -eq 'pdfcraft') {
        if ([System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($sample), 0, 5) -ne '%PDF-') { $problems += 'the saved file is no longer a PDF' }
    } elseif ((Get-FileHash $sample).Hash -eq $hash0) { $problems += 'the file was not saved with a change' }
    if ($problems.Count) { Fail "S5-$id" ($problems -join '; ') } else { Pass "S5-$id" 'drew, took a key and click, redrew after resize, saved' }
}
}

if (Want 'S7') {
# --- S7: unsaved text offered again after a forced stop ---
$rec = Join-Path $Work 'recover.md'
[System.IO.File]::WriteAllText($rec, "# Recover`r`n")
Stop-Margin
$psi = New-Object System.Diagnostics.ProcessStartInfo $Capture
$psi.UseShellExecute = $false
$psi.EnvironmentVariables['MARGIN_CAPTURE'] = "open:$($rec.Replace('\','/'));wait:2500;type:UNSAVED-TEXT;wait:60000"
$p7 = Track ([System.Diagnostics.Process]::Start($psi))
Start-Sleep -Seconds 15
Stop-Process -Id $p7.Id -Force
Start-Sleep -Seconds 2
$null = Run-Capture 's7' @('wait:6000', "shot:$(Shot 's7-restart')", 'quit') 120
if ((Get-Content $rec -Raw) -match 'UNSAVED') { Fail 'S7' 'the text was saved to the file before the stop; nothing to recover' }
elseif (-not (Test-Path (Join-Path $Out 's7-restart.png'))) { Fail 'S7' 'no shot after the restart' }
else { Pass 'S7' 'restarted after Stop-Process -Force; the offer needs a look in s7-restart.png' }
}

if (Want 'S10') {
# --- S10: zoom ---
$z = Join-Path $Work 'zoom.md'
[System.IO.File]::WriteAllText($z, "# Zoom`r`n`r`nSome text to scale.`r`n")
$steps = "open:$($z.Replace('\','/'))", 'wait:2500', 'zoom:100', "shot:$(Shot 's10-100')", 'zoom:150', "shot:$(Shot 's10-150')", 'zoom:100', 'wait:100', 'key:ctrl-=', 'wait:100', 'frame', "shot:$(Shot 's10-ctrl-plus')", 'quit'
if (-not (Run-Capture 's10' $steps)) { Fail 'S10' 'the capture run did not finish' }
else {
    $a = Pixel-Hash (Join-Path $Out 's10-100.png'); $b = Pixel-Hash (Join-Path $Out 's10-150.png'); $c = Pixel-Hash (Join-Path $Out 's10-ctrl-plus.png')
    if ($a -eq $b) { Fail 'S10' 'zoom 150 looks like zoom 100' }
    elseif ($a -eq $c) { Fail 'S10' 'Ctrl+= changed nothing' }
    else { Pass 'S10' 'zoom 100 and 150 differ and Ctrl+= zooms in' }
}
}

Stop-Margin
$Results | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $Out 'results.json') -Encoding UTF8
Set-Content (Join-Path $Out 'done') 'done'
