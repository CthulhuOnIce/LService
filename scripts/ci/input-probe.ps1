# A window for the Windows desktop end-to-end test: a full-screen magenta form with a text box.
# It logs what reaches it (keys typed into the box, clicks with their screen position) to -Log,
# so the test can check that remote input arrives in the logged-in session where it should.
param([string]$Log = "$env:PUBLIC\lservice-probe.log")
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Set-Content -Path $Log -Value "started" -Encoding ascii
$f = New-Object Windows.Forms.Form
$f.Text = 'LService input probe'
$f.FormBorderStyle = 'None'
$f.WindowState = 'Maximized'
$f.TopMost = $true
$f.BackColor = [Drawing.Color]::FromArgb(255, 0, 255)
$t = New-Object Windows.Forms.TextBox
$t.Font = New-Object Drawing.Font('Segoe UI', 28)
$t.Width = 700
$t.Location = New-Object Drawing.Point(40, 40)
$f.Controls.Add($t)
$t.Add_TextChanged({ Add-Content -Path $Log -Value "text $($t.Text)" -Encoding ascii })
$f.Add_MouseDown({ param($s, $e) $p = [Windows.Forms.Cursor]::Position; Add-Content -Path $Log -Value "click $($e.Button) $($p.X) $($p.Y)" -Encoding ascii; $t.Focus() | Out-Null })
$f.Add_Shown({ $f.Activate(); Add-Content -Path $Log -Value "shown $([Windows.Forms.Screen]::PrimaryScreen.Bounds.Width) $([Windows.Forms.Screen]::PrimaryScreen.Bounds.Height)" -Encoding ascii })
[Windows.Forms.Application]::Run($f)
