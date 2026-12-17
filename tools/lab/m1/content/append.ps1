param([string]$Path, [string]$Text)
Add-Content -LiteralPath $Path -Value $Text -Encoding Ascii
