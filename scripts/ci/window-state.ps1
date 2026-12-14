# Prints JSON about the top-level window with class -Class on this session's desktop:
# whether it exists and is visible, its rectangle, and its display affinity (17 = excluded from capture).
param([Parameter(Mandatory)][string]$Class)
Add-Type -Namespace W -Name U -MemberDefinition @'
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string cls, string title);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
[DllImport("user32.dll")] public static extern bool GetWindowDisplayAffinity(IntPtr h, out uint a);
public struct RECT { public int Left, Top, Right, Bottom; }
'@
$h = [W.U]::FindWindow($Class, [NullString]::Value)
if ($h -eq [IntPtr]::Zero) { '{"found":false}'; exit }
$r = New-Object W.U+RECT; [void][W.U]::GetWindowRect($h, [ref]$r)
$a = [uint32]0; [void][W.U]::GetWindowDisplayAffinity($h, [ref]$a)
@{ found = $true; visible = [W.U]::IsWindowVisible($h); x = $r.Left; y = $r.Top; w = $r.Right - $r.Left; h = $r.Bottom - $r.Top; affinity = $a } | ConvertTo-Json -Compress
