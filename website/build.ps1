# Puts index.html, the word lists, ime.js and the font into the one file that is handed out: macime.html.
$d = $PSScriptRoot; $utf8 = New-Object Text.UTF8Encoding $false
$page = [IO.File]::ReadAllText("$d\index.html")
$font = [Convert]::ToBase64String([IO.File]::ReadAllBytes("$d\host.woff2"))
$page = $page.Replace('url(host.woff2)', "url(data:font/woff2;base64,$font)")
foreach ($f in 'words.js', 'words-en.js', 'ime.js') { $page = $page.Replace("<script src=`"$f`"></script>", "<script>`n" + [IO.File]::ReadAllText("$d\$f") + "`n</script>") }
if ($page -match 'src="|url\(host') { throw 'something was not put in' }
[IO.File]::WriteAllText("$d\macime.html", $page, $utf8)
"macime.html $([math]::Round((Get-Item "$d\macime.html").Length / 1KB)) KB"