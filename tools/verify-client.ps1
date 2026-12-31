#requires -Version 7.2
<#
.SYNOPSIS
只读检查 VoidCast Community 构建目录；不运行 Setup、Studio、MSI 或其中任何程序，不安装、不提取到磁盘。
.EXAMPLE
pwsh -NoProfile -File .\verify-client.ps1 -BuildDir D:\Build\community-qa -Qa -StudioDir D:\Build\Community
.EXAMPLE
pwsh -NoProfile -File .\verify-client.ps1 -BuildDir D:\Build\client-ce -Edition Community -StudioDir D:\Build\Community
.NOTES
需 Windows x64、PowerShell Core、WiX 3.14 DTF（可用 -WixDir 指定目录）。脚本只读、失败即终止。
要求 verified-build.json 和标准文件名；-Qa 仅用于明确标记的测试产物。
可用 -RequireNdi 强制要求随附 NDI® 运行库安装程序。
静态验证不等同于 Setup 的发布者签名、安装/卸载/升级或实际 UI、音频、设备测试。
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory, Position=0)][string]$BuildDir,
    [ValidateSet('Community')][string]$Edition='Community',
    [switch]$Qa,
    [string]$SetupName,
    [string]$StudioDir,
    [string]$WixDir = (Join-Path $PSScriptRoot 'wix314'),
    [switch]$RequireNdi
)
$ErrorActionPreference='Stop'
Set-StrictMode -Version Latest
function Require([bool]$ok,[string]$why) { if (!$ok) { throw "Verification failed: $why" } }
function Equal($actual,$expected,[string]$what) {
    if (![string]::Equals([string]$actual,[string]$expected,[StringComparison]::Ordinal)) {
        throw "$what mismatch: actual [$actual], expected [$expected]"
    }
}
function SameSet($actual,$expected,[string]$what) {
    [string[]]$a=@($actual)
    [string[]]$b=@($expected)
    [Array]::Sort($a,[StringComparer]::Ordinal)
    [Array]::Sort($b,[StringComparer]::Ordinal)
    Equal $a.Length $b.Length "$what count"
    for ($i=0;$i -lt $a.Length;$i++) { Equal $a[$i] $b[$i] "$what item $i" }
}
function ShaPath([string]$path) { (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLowerInvariant() }
function ShaStream([IO.Stream]$io) { (Get-FileHash -Algorithm SHA256 -InputStream $io).Hash.ToLowerInvariant() }
function Id24([string]$s) {
    [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($s))).Substring(0,24).ToLowerInvariant()
}
function IdGuid([string]$s) {
    [byte[]]$ns=[Convert]::FromHexString('ef39f8cc135144f3aa6bbfe453ab9df1')
    $b=[Security.Cryptography.SHA1]::HashData([byte[]]($ns+[Text.Encoding]::UTF8.GetBytes($s)))
    $b[6]=($b[6] -band 15) -bor 80
    $b[8]=($b[8] -band 63) -bor 128
    ([guid]::ParseExact([Convert]::ToHexString($b,0,16),'N')).ToString('B').ToUpperInvariant()
}
function LocalPath([string]$path,[bool]$folder=$false) {
    $f=Get-Item -Force -LiteralPath $path
    Require ($f.PSProvider.Name -eq 'FileSystem' -and !$f.FullName.StartsWith('\\') -and
        !($f.Attributes -band [IO.FileAttributes]::ReparsePoint) -and $f.PSIsContainer -eq $folder) "Not a plain local path: $path"
    $f.FullName
}
function ReadHashAt([IO.Stream]$io,[long]$offset,[long]$length) {
    Require ($offset -ge 0 -and $length -gt 0 -and $offset+$length -le $io.Length) 'PE resource bounds'
    $io.Position=$offset
    $buf=[byte[]]::new(1MB)
    $alg=[Security.Cryptography.IncrementalHash]::CreateHash([Security.Cryptography.HashAlgorithmName]::SHA256)
    try {
        while ($length -gt 0) {
            $n=$io.Read($buf,0,[int][math]::Min([long]$buf.Length,$length))
            Require ($n -gt 0) 'Unexpected end of PE resource'
            $alg.AppendData($buf,0,$n)
            $length-=$n
        }
        [Convert]::ToHexString($alg.GetHashAndReset()).ToLowerInvariant()
    } finally { $alg.Dispose() }
}
# 对照 C# 宿主的调用点，只读元数据和方法体，不加载或执行被测程序集。
function TokenHex($handle) {
    $token=[System.Reflection.Metadata.Ecma335.MetadataTokens]::GetToken([System.Reflection.Metadata.EntityHandle]$handle)
    [Convert]::ToHexString([BitConverter]::GetBytes($token))
}
function CheckHostMethods($md,$pe,[bool]$startupOption,[string]$ndiSiteToken,[bool]$ndiChoice) {
    $ndiLauncher=$ndiChoice -and !$Qa
    $calls=@{}
    $bodies=@{}
    $expected='Setup.Open','Setup.Run','Setup.Install','Setup.Verify','InstallPlan.get_Studio',
        'InstallPlan.CheckFile','InstallPlan.RecheckDestination','InstallPlan.Evaluate',
        'InstallPlan.CheckMenu','InstallPlan.CheckDesktop','InstallPlan.InitialFolder'
    if ($bundledNdi) { $expected+='SetupWindow.OpenNdiWebsite' }
    if ($ndiChoice) { $expected+=@('NdiRuntime.Installed','NdiRuntime.Complete') }
    if ($ndiLauncher) { $expected+=@('NdiRuntime.RunWizard','VerifiedInstaller..ctor','VerifiedInstaller.Lock') }
    $linkChecks=@('InstallPlan.CheckMenu','InstallPlan.CheckDesktop')
    if ($startupOption) {
        $expected+=@('InstallPlan.CheckStartup','InstallPlan.StartupEnabled')
        $linkChecks+='InstallPlan.CheckStartup'
    }
    foreach ($h in $md.TypeDefinitions) {
        $t=$md.GetTypeDefinition($h)
        $type=$md.GetString($t.Name)
        if ($ndiLauncher -and $type -ceq 'VerifiedInstaller') {
            $owner=$md.GetTypeDefinition($t.GetDeclaringType())
            Equal ($md.GetString($owner.Name)) 'NdiRuntime' 'NDI installer lock owner'
            foreach ($fh in $t.GetFields()) {
                $field=$md.GetFieldDefinition($fh)
                if ($md.GetString($field.Name) -ceq 'FileName') {
                    Require (([int]$field.Attributes -band 32) -eq 32) 'Expected readonly NDI installer path'
                    $calls.Add('VerifiedInstaller.FileName',(TokenHex $fh))
                }
            }
        } elseif ($md.GetString($t.Namespace) -cne 'VoidCast.Client') { continue }
        if ($type -ceq 'InstallPlan') {
            $row=[System.Reflection.Metadata.Ecma335.MetadataTokens]::GetRowNumber([System.Reflection.Metadata.EntityHandle]$h)
            Require ($row -lt 32) 'Unexpected InstallPlan metadata index'
            $sig='00010112'+($row*4).ToString('X2')
            foreach ($fh in $t.GetFields()) {
                if ($md.GetString($md.GetFieldDefinition($fh).Name) -ceq 'DirectoryName') {
                    $calls.Add('DirectoryName',(TokenHex $fh))
                } elseif ($startupOption -and $md.GetString($md.GetFieldDefinition($fh).Name) -ceq 'Startup') {
                    $calls.Add('Startup',(TokenHex $fh))
                }
            }
        }
        foreach ($mh in $t.GetMethods()) {
            $m=$md.GetMethodDefinition($mh)
            $id=$type+'.'+$md.GetString($m.Name)
            Require ($id -notmatch 'Practice|LaunchLesson') "Unexpected practice entry: $id"
            if (!$ndiLauncher) { Require ($id -cne 'NdiRuntime.RunWizard') 'Unexpected NDI launcher in QA or unbundled installer' }
            if ($id -cnotin $expected) { continue }
            $calls.Add($id,(TokenHex $mh))
            $il=[System.Reflection.Metadata.PEReaderExtensions]::GetMethodBody($pe,$m.RelativeVirtualAddress)
            $bodies.Add($id,[Convert]::ToHexString($il.GetILBytes()))
            if ($id -ceq 'Setup.Open') { $openSig=[Convert]::ToHexString($md.GetBlobBytes($m.Signature)) }
        }
    }
    SameSet $bodies.Keys $expected 'Installer control methods'
    Equal $openSig $sig 'Setup.Open must accept only InstallPlan'
    $startApi='ProcessStartInfo..ctor','ProcessStartInfo.set_FileName','ProcessStartInfo.set_WorkingDirectory',
        'ProcessStartInfo.set_UseShellExecute','Process.Start'
    if ($ndiLauncher) { $startApi+=@('Process.WaitForExit','Process.get_ExitCode') }
    $refs=@()
    foreach ($h in $md.MemberReferences) {
        $ref=$md.GetMemberReference($h)
        if ($ref.Parent.Kind -ne 'TypeReference') { continue }
        $t=$md.GetTypeReference([System.Reflection.Metadata.TypeReferenceHandle]$ref.Parent)
        $type=$md.GetString($t.Name)
        $id=$type+'.'+$md.GetString($ref.Name)
        if ($type -cin 'Process','ProcessStartInfo') {
            Equal ($md.GetString($t.Namespace)) 'System.Diagnostics' 'Installer launch API namespace'
            $refs+=$id
        } elseif ($ndiLauncher -and $id -ceq 'Environment.get_SystemDirectory') {
            Equal ($md.GetString($t.Namespace)) 'System' 'NDI wizard working directory'
        } elseif ($ndiLauncher -and $id -cin 'SHA256.Create','HashAlgorithm.ComputeHash') {
            Equal ($md.GetString($t.Namespace)) 'System.Security.Cryptography' 'NDI installer hash API'
        } elseif ($id -ceq 'Help.ShowHelp') {
            Require $bundledNdi 'Unexpected help link without NDI component'
            Equal ($md.GetString($t.Namespace)) 'System.Windows.Forms' 'Website help API namespace'
        } elseif ($id -ceq 'File.Open') {
            Equal ($md.GetString($t.Namespace)) 'System.IO' 'File check API namespace'
        } else { continue }
        $calls.Add($id,(TokenHex $h))
    }
    SameSet $refs $startApi 'GUI launch API (no command arguments)'
    if ($ndiLauncher) {
        # The only permitted shell launch is the pinned GUI with no arguments.
        $wizard='73'+$calls['ProcessStartInfo..ctor']+'25027B'+$calls['VerifiedInstaller.FileName']+
            '6F'+$calls['ProcessStartInfo.set_FileName']+'2528'+$calls['Environment.get_SystemDirectory']+
            '6F'+$calls['ProcessStartInfo.set_WorkingDirectory']+'25176F'+$calls['ProcessStartInfo.set_UseShellExecute']+
            '28'+$calls['Process.Start']
        $body=$bodies['NdiRuntime.RunWizard']
        Require ($body.StartsWith($wizard,[StringComparison]::Ordinal)) 'Expected argument-free vendor wizard'
        Require ($body.Contains('6F'+$calls['Process.WaitForExit']) -and $body.Contains('6F'+$calls['Process.get_ExitCode'])) 'Expected wizard exit check'
        $body=$bodies['NdiRuntime.Complete']
        $probe=$body.IndexOf('28'+$calls['NdiRuntime.Installed'],[StringComparison]::Ordinal)
        $pin=$body.IndexOf('73'+$calls['VerifiedInstaller..ctor'],[StringComparison]::Ordinal)
        $launch=$body.IndexOf('28'+$calls['NdiRuntime.RunWizard'],[StringComparison]::Ordinal)
        $reprobe=$body.LastIndexOf('28'+$calls['NdiRuntime.Installed'],[StringComparison]::Ordinal)
        Require ($probe -ge 0 -and $pin -gt $probe -and $launch -gt $pin -and $reprobe -gt $launch) 'Expected detection, verification, wizard, and detection'
        $lock=$bodies['VerifiedInstaller..ctor']
        Require ($lock.Contains('28'+$calls['VerifiedInstaller.Lock']) -and $lock.Contains('28'+$calls['SHA256.Create']) -and
            $lock.Contains('6F'+$calls['HashAlgorithm.ComputeHash'])) 'Expected locked NDI package verification'
    }
    if ($bundledNdi) {
        Require ($ndiSiteToken -and $calls.ContainsKey('Help.ShowHelp')) 'Missing NDI website help link'
        # ldarg.0; ldstr <approved website>; call Help.ShowHelp; ret
        Equal $bodies['SetupWindow.OpenNdiWebsite'] ('0272'+$ndiSiteToken+'28'+$calls['Help.ShowHelp']+'2A') 'Fixed NDI website only'
    }
    # new ProcessStartInfo { FileName=plan.Studio, WorkingDirectory=plan.DirectoryName, UseShellExecute=false }
    $open='73'+$calls['ProcessStartInfo..ctor']+'25026F'+$calls['InstallPlan.get_Studio']+
        '6F'+$calls['ProcessStartInfo.set_FileName']+'25027B'+$calls['DirectoryName']+
        '6F'+$calls['ProcessStartInfo.set_WorkingDirectory']+'25166F'+$calls['ProcessStartInfo.set_UseShellExecute']+
        '28'+$calls['Process.Start']
    Require ($bodies['Setup.Open'].StartsWith($open,[StringComparison]::Ordinal)) 'Expected direct GUI launch without arguments'
    # File.Open(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None)
    Require ($calls.ContainsKey('File.Open') -and $bodies['InstallPlan.CheckFile'].Contains('0219191628'+$calls['File.Open'])) 'Expected exclusive file check'
    foreach ($step in 'InstallPlan.Evaluate','InstallPlan.RecheckDestination') {
        foreach ($check in @('InstallPlan.CheckFile')+$linkChecks) {
            Require ($bodies[$step].Contains('28'+$calls[$check])) "Missing $step -> $check"
        }
    }
    if ($startupOption) {
        Require ($calls.ContainsKey('Startup') -and $bodies['Setup.Install'].Contains('7B'+$calls['Startup'])) 'Missing startup selection in MSI transaction'
    }
    foreach ($check in $linkChecks) {
        Require ($bodies[$check].Contains('28'+$calls['InstallPlan.CheckFile'])) "Missing shortcut in-use check: $check"
    }
    $body=$bodies['Setup.Run']
    $recheck=$body.IndexOf('28'+$calls['InstallPlan.RecheckDestination'],[StringComparison]::Ordinal)
    $install=$body.IndexOf('28'+$calls['Setup.Install'],[StringComparison]::Ordinal)
    $verify=$body.IndexOf('28'+$calls['Setup.Verify'],[StringComparison]::Ordinal)
    Require ($recheck -ge 0 -and $install -gt $recheck -and $verify -gt $install) 'Expected destination recheck, MSI install, and payload verification'
}
function InspectPE([string]$path,[bool]$gui,[bool]$setup=$false,[bool]$ndiBootstrapper=$false) {
    $io=[IO.File]::OpenRead($path)
    $pe=$null
    try {
        $pe=[System.Reflection.PortableExecutable.PEReader]::new($io)
        $headers=$pe.PEHeaders
        if ($ndiBootstrapper) {
            # The hash-pinned vendor package is an x86 GUI bootstrapper.
            Equal $headers.CoffHeader.Machine 'I386' "$path Machine"
            Equal $headers.PEHeader.Magic 'PE32' "$path Magic"
        } else {
            Equal $headers.CoffHeader.Machine 'Amd64' "$path Machine"
            Equal $headers.PEHeader.Magic 'PE32Plus' "$path Magic"
        }
        Require (!([int]$headers.CoffHeader.Characteristics -band 0x2000) -and ($setup -or $headers.PEHeader.AddressOfEntryPoint -gt 0)) "Executable: $path"
        if ($gui) { Equal $headers.PEHeader.Subsystem 'WindowsGui' "$path Subsystem" }
        if (!$setup) { return }
        $md=[System.Reflection.Metadata.PEReaderExtensions]::GetMetadataReader($pe)
        $entry=$headers.CorHeader.EntryPointTokenOrRelativeVirtualAddress
        Require (($entry -band 0xFF000000) -eq 0x06000000) 'Expected a managed entry point'
        $main=$md.GetMethodDefinition([System.Reflection.Metadata.Ecma335.MetadataTokens]::MethodDefinitionHandle($entry -band 0x00FFFFFF))
        Equal ($md.GetString($main.Name)) 'Main' 'Entry method'
        Equal ($md.GetString($md.GetTypeDefinition($main.GetDeclaringType()).Name)) 'Program' 'Entry type'
        Equal ([Convert]::ToHexString($md.GetBlobBytes($main.Signature))) '000008' 'Static int Main() with no command line'
        $h=[System.Reflection.Metadata.Ecma335.MetadataTokens]::UserStringHandle(0)
        $qaPaths=@()
        $ndiSiteToken=$null
        $literals=[Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        do {
            $h=[System.Reflection.Metadata.Ecma335.MetadataReaderExtensions]::GetNextHandle($md,$h)
            if ($h.IsNil) { break }
            $literal=$md.GetUserString($h)
            [void]$literals.Add($literal)
            if ($bundledNdi -and $literal -ceq 'https://ndi.video/') {
                $offset=[System.Reflection.Metadata.Ecma335.MetadataTokens]::GetHeapOffset($h)
                $ndiSiteToken=[Convert]::ToHexString([BitConverter]::GetBytes([int](0x70000000 + $offset)))
                continue
            }
            if ($literal -cin '.lnk','使用指南.lnk') { continue } # CheckMenu / CheckDesktop
            Require ($literal -notmatch '--[a-z]|\.(?:cmd|bat|ps1|vbs|vbe|js|jse|wsf|wsh|hta|py|lnk|url)\b|(?:cmd|powershell|pwsh|msiexec|wscript|cscript|mshta)\.exe\b') 'Unapproved host entry or script'
            if ($literal -ceq '请输入本机完整路径，例如 D:\Apps\') { continue }
            if ($literal -match '(?:[a-z]:[\\/]|vc-test-|VCTESTROOT|\\\.codex\\)') {
                Require $Qa 'Unexpected QA or build path in production host'
                $qaPaths+=$literal
            }
        } while ($true)
        foreach ($s in '.lnk','使用指南.lnk','文件占用检查通过','请保存工程并退出 ','请关闭使用该文件的程序。',
                '文件正在使用中。请保存工程并退出 VoidCast。','创建桌面快捷方式','Location','Desktop',' INSTALLDIR="','" VCDESKTOP=') {
            Require $literals.Contains($s) "Expected installer check or setting: $s"
        }
        $startupOption=$md.GetAssemblyDefinition().Version -ge [version]'0.1.8.0'
        if ($startupOption) {
            foreach ($s in '开机自启动','Startup',' VCSTARTUP=') {
                Require $literals.Contains($s) "Expected installer startup setting: $s"
            }
        }
        $ndiChoice=$literals.Contains('安装 NDI® 运行库')
        if ($bundledNdi) {
            Require $literals.Contains('NDI® is a registered trademark of Vizrt NDI AB.') 'Missing NDI trademark notice'
            Require ($ndiChoice -and $literals.Contains('NDI®') -and !$literals.Contains('ndi.video')) 'Expected NDI choice and linked mark'
        } else { Require (!$ndiChoice) 'Unexpected NDI option in unbundled setup' }
        CheckHostMethods $md $pe $startupOption $ndiSiteToken $ndiChoice
        $types=@()
        $p=@{}
        foreach ($h in $md.TypeDefinitions) {
            $t=$md.GetTypeDefinition($h)
            if ($md.GetString($t.Namespace) -cne 'VoidCast.Client') { continue }
            $typeName=$md.GetString($t.Name)
            $types+=$typeName
            if ($typeName -cne 'Product') { continue }
            foreach ($fh in $t.GetFields()) {
                $f=$md.GetFieldDefinition($fh)
                $k=$md.GetString($f.Name)
                if ($k -cin 'Files','Digests') {
                    Equal ([Convert]::ToHexString($md.GetBlobBytes($f.Signature))) '061D0E' "Host $k string[]"
                    Require (([int]$f.Attributes -band 48) -eq 48) "Host $k must be static readonly"
                    $p.Add($k,$true)
                    continue
                }
                $c=$md.GetConstant($f.GetDefaultValue())
                $b=$md.GetBlobBytes($c.Value)
                if ($k -cin 'InstalledBytes','PayloadBytes') {
                    Equal $c.TypeCode 'Int64' $k
                    $p.Add($k,[BitConverter]::ToInt64($b,0))
                } else {
                    Equal $c.TypeCode 'String' $k
                    $p.Add($k,[Text.Encoding]::Unicode.GetString($b))
                }
            }
        }
        foreach ($t in 'Program','Setup','SetupWindow','Product') { Require ($types -ccontains $t) "Setup type: $t" }
        $keys='Name Edition Executable Lesson Version Code UpgradeCode PackageCode MsiHash AppHash TestRoot InstalledBytes'.Split(' ')
        $keys+=@('PayloadBytes','InstallKey','Files','Digests')
        # 元数据中的文件名和摘要须齐全。权威的逐项对应关系由下方 CAB、报告、暂存文件三方比对。
        foreach ($rel in $paths) {
            Require $literals.Contains($rel.Replace('/','\')) "Host file literal: $rel"
            Require $literals.Contains($sums[$rel]) "Host digest literal: $rel"
        }
        if ($Qa) {
            foreach ($pathLiteral in $qaPaths) {
                Require ($pathLiteral -ceq $p.TestRoot -or $pathLiteral -ceq ($p.TestRoot+'\')) 'Unexpected path outside QA test root'
            }
        }
        SameSet $p.Keys $keys 'Setup constants and manifests'
        Equal ($md.GetAssemblyDefinition().Version.ToString()) ($p.Version+'.0') 'Setup assembly version'
        $rs=$headers.CorHeader.ResourcesDirectory
        $rva=[long]$rs.RelativeVirtualAddress
        $section=@($headers.SectionHeaders | Where-Object { $rva -ge $_.VirtualAddress -and $rva+$rs.Size -le $_.VirtualAddress+$_.SizeOfRawData })
        Equal $section.Count 1 'Managed PE resources section'
        $start=$rva-$section[0].VirtualAddress+$section[0].PointerToRawData
        $resources=@{}
        $source=[IO.File]::OpenRead($path)
        try {
            $manifest=@($headers.SectionHeaders | Where-Object Name -ceq '.rsrc')
            Equal $manifest.Count 1 'Native PE resources'
            Require ($manifest[0].SizeOfRawData -lt 4MB) 'Native resources too big'
            $source.Position=$manifest[0].PointerToRawData
            $bytes=[byte[]]::new($manifest[0].SizeOfRawData)
            Equal ($source.Read($bytes,0,$bytes.Length)) $bytes.Length 'Manifest read'
            $text=[Text.Encoding]::UTF8.GetString($bytes)
            Require ($text -cmatch '<requestedExecutionLevel\s+level="asInvoker"\s+uiAccess="false"\s*/>' -and $text -cnotmatch 'requireAdministrator|highestAvailable') 'Setup must be asInvoker'
            foreach ($rh in $md.ManifestResources) {
                $res=$md.GetManifestResource($rh)
                $k=$md.GetString($res.Name)
                Require ($res.Implementation.IsNil -and $res.Offset -ge 0 -and $res.Offset+4 -lt $rs.Size) "Embedded resource: $k"
                $source.Position=$start+$res.Offset
                $size=[byte[]]::new(4)
                Equal ($source.Read($size,0,4)) 4 "$k size prefix"
                $count=[BitConverter]::ToUInt32($size,0)
                Require ($count -gt 0 -and $count+$res.Offset+4 -le $rs.Size) "Size of $k"
                $resources.Add($k,(ReadHashAt $source $source.Position $count))
            }
        } finally { $source.Dispose() }
        SameSet $resources.Keys @('VoidCast.Payload','VoidCast.Pulse','VoidCast.Mark') 'Setup resources'
        Equal $resources['VoidCast.Payload'] $msiSha 'Embedded Payload.msi SHA256'
        Equal $resources['VoidCast.Mark'] $sums['assets/brand/voidcast-logo-256.png'] 'Embedded logo'
        Equal $resources['VoidCast.Pulse'] '3cbd90e9760b2ecda484301eb4a05b7e193e7bbc204215ebe70f9492706649d0' 'Embedded pulse'
        $p
    } finally {
        if ($pe) { $pe.Dispose() }
        $io.Dispose()
    }
}
Require ($IsWindows -and [Environment]::Is64BitProcess) 'Use Windows x64 pwsh'
$Edition='Community' # Normalize the case-insensitive command-line value.
$base="VoidCast $Edition"
$app="$base.exe"
$stem="VoidCast-$Edition-Setup.exe"
if ($Qa) { $stem='TestOnly-'+$stem }
if (!$SetupName) { $SetupName=$stem }
Equal $SetupName $stem 'Standard setup filename'
$root=LocalPath $BuildDir $true
$client=LocalPath (Join-Path $root 'Client') $true
$setupFile=LocalPath (Join-Path $root $SetupName)
$msi=LocalPath (Join-Path $root 'Payload.msi')
$report=Join-Path $root 'verified-build.json'
$paths=@(
    $app,'使用指南.txt',
    'assets/brand/tokens.json','assets/brand/voidcast-icon.ico','assets/brand/voidcast-logo-256.png',
    'assets/brand/voidcast-logo.png','assets/brand/voidcast-app-icon.png','assets/community/night-signal.json',
    'assets/samples/stage_kinetic_loop.gif','assets/samples/stage_monolith_still.png',
    'Lessons/随拍光球/随拍光球.voidshow','Lessons/潮汐练习室/潮汐练习室.voidshow','Lessons/潮汐练习室/雨点点名.lrc',
    'Lessons/随拍光球/media/pool.png','Lessons/随拍光球/media/coral.png','Lessons/随拍光球/media/cyan.png',
    'Runtime/voidcast-network.exe','Runtime/voidcast-transfer.exe','Runtime/voidcast-spout.exe',
    'Runtime/ffmpeg.exe','Runtime/ffprobe.exe','Licenses/LICENSE','Licenses/NOTICE',
    'Licenses/LICENSE-EXCEPTION-PLUGINS.md','Licenses/Spout2-LICENSE.txt','Licenses/SpoutSDK-LICENSE.txt'
)
foreach ($n in ('FFmpeg-SOURCES.md','Gyan-FFmpeg-LICENSE.txt','Gyan-FFmpeg-README.txt','ffmpeg-L.txt','ffprobe-L.txt',
    'ffmpeg-buildconf.txt','ffprobe-buildconf.txt','ffmpeg-version.txt','ffprobe-version.txt','Upstream-LICENSE.md',
    'Upstream-COPYING.GPLv2.txt','Upstream-COPYING.GPLv3.txt','Upstream-COPYING.LGPLv2.1.txt','Upstream-COPYING.LGPLv3.txt')) {
    $paths+="Licenses/FFmpeg/$n"
}
$ndiFile='Runtime/NDI 6 Runtime.exe'
$ndiNotice='Licenses/NDI/NOTICE.txt'
$bundledNdi=Test-Path -LiteralPath (Join-Path $client $ndiFile) -PathType Leaf
if ($RequireNdi) { Require $bundledNdi 'NDI Runtime installer required' }
if ($bundledNdi) { $paths+=@($ndiFile,$ndiNotice) }
$dirs=@{}
foreach ($rel in $paths) {
    $pos=$rel.LastIndexOf('/')
    while ($pos -gt 0) {
        $dir=$rel.Substring(0,$pos)
        $dirs[$dir]='D'+(Id24 $dir)
        $pos=$dir.LastIndexOf('/')
    }
}
$actualFiles=@()
$actualDirs=@()
foreach ($item in (Get-ChildItem -LiteralPath $client -Force -Recurse)) {
    Require (!($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) "No linked content: $item"
    $rel=[IO.Path]::GetRelativePath($client,$item.FullName).Replace('\','/')
    if ($item.PSIsContainer) { $actualDirs+=$rel } else { $actualFiles+=$rel }
}
SameSet $actualFiles $paths 'Client files'
SameSet $actualDirs $dirs.Keys 'Client directories'
$sums=@{}
$sizes=@{}
$total=0L
foreach ($rel in $paths) {
    $path=Join-Path $client $rel
    $sizes[$rel]=(Get-Item -LiteralPath $path).Length
    Require ($sizes[$rel] -gt 0) "Empty file: $rel"
    $total+=$sizes[$rel]
    $sums[$rel]=ShaPath $path
    if ($rel -ceq $ndiFile) {
        Equal $sizes[$rel] 11277792 'NDI Runtime size'
        Equal $sums[$rel] '5972cca54649039318ff5f167fd9940270cafc09678b01e0c35695382270a144' 'NDI Runtime'
        $signature=Get-AuthenticodeSignature -LiteralPath $path
        Equal $signature.Status 'Valid' 'NDI Runtime signature'
        Equal $signature.SignatureType 'Authenticode' 'NDI Runtime embedded signature'
        Equal ($signature.SignerCertificate.GetNameInfo('SimpleName',$false)) 'Vizrt AG' 'NDI Runtime publisher'
        InspectPE $path $true $false $true
    } elseif ($rel -ceq $ndiNotice) {
        $text=Get-Content -LiteralPath $path -Raw -Encoding utf8
        Require ($text.Contains('NDI® is a registered trademark of Vizrt NDI AB.') -and $text.Contains('https://ndi.video/')) 'NDI license notice'
    } elseif ($rel.EndsWith('.exe')) { InspectPE $path ($rel -ceq $app) }
}
Equal $sums['Runtime/ffmpeg.exe'] '3ab4a9c404504ebff6662d6a48661db952f88ee7fb7d5949a711cad7a763b2cf' 'FFmpeg'
Equal $sums['Runtime/ffprobe.exe'] 'ff181a5b52664aae7a9f673c3a718440706b33511e8a3e38064ff4f21f1a7bed' 'FFprobe'
$setupSha=ShaPath $setupFile
$msiSha=ShaPath $msi
$product=InspectPE $setupFile $true $true
$version=$product.Version
Require ($version -cmatch '^[0-9]+\.[0-9]+\.[0-9]+$') 'Version'
Equal (Get-Content -LiteralPath (Join-Path $client '使用指南.txt') -Encoding utf8 -TotalCount 1) "VoidCast Community 使用指南 · $version" 'User guide version'
$startupOption=[version]$version -ge [version]'0.1.8'
$name=$base
$identity="VoidCast.$Edition"
$reg="Software\VoidCast\Install\$Edition"
if ($Qa) {
    Require ($product.TestRoot -match '^[a-z]:\\(?:[^\\]+\\)*vc-test-[^\\]+$') 'QA test directory'
    $suffix=Id24 $product.TestRoot
    $identity+=".Test.$suffix"
    $name+=' (QA '+$suffix.Substring(0,8)+')'
    $reg="Software\$identity"
} else { Equal $product.TestRoot '' 'Release must not use TestRoot' }
$upgrade=IdGuid $identity
$code=IdGuid "$identity|$version"
$expectedProduct=@{Name=$name;Edition=$Edition;Executable=$app;Lesson='Lessons\随拍光球\随拍光球.voidshow';Code=$code;
    UpgradeCode=$upgrade;MsiHash=$msiSha;AppHash=$sums[$app];InstalledBytes=$total}
$expectedProduct.PayloadBytes=(Get-Item -LiteralPath $msi).Length
$expectedProduct.InstallKey=$reg
foreach ($k in $expectedProduct.Keys) { Equal $product[$k] $expectedProduct[$k] "Setup $k" }
$hasReport=Test-Path -LiteralPath $report -PathType Leaf
$data=Get-Content -LiteralPath (LocalPath $report) -Raw -Encoding utf8 | ConvertFrom-Json -AsHashtable
SameSet $data.files.Keys $paths 'Build report files'
foreach ($k in $paths) { Equal $data.files[$k] $sums[$k] "Report $k" }
$fields=@{name=$name;variant='community';version=$version;test=[bool]$Qa;msi=$msiSha;setup=$setupSha;product_code=$code;upgrade_code=$upgrade;package_code=$product.PackageCode;installed_bytes=$total}
Require ($data.test -is [bool]) 'Report test flag'
Require ($data.ndi_runtime -is [bool] -and $data.ndi_runtime -eq $bundledNdi) 'Report NDI Runtime flag'
foreach ($k in $fields.Keys) { Equal $data[$k] $fields[$k] "Report $k" }
if ($StudioDir) {
    $origin=LocalPath $StudioDir $true
    $manifest=Get-Content -Raw -Encoding utf8 -LiteralPath (LocalPath (Join-Path $origin 'BUILD-MANIFEST.json')) | ConvertFrom-Json
    Equal $manifest.version $version 'Studio version'
    Equal $manifest.architecture 'x64' 'Studio architecture'
    Equal $manifest.platform 'windows' 'Studio platform'
    Equal $manifest.schema 2 'Studio manifest schema'
    Equal $manifest.product $base 'Studio product'
    Require ($manifest.components.go -eq $true -and $manifest.components.spout -eq $true) 'Studio bridge components'
    $backends='dshow,wasapi,system-output,app-output'
    Equal ($manifest.audio_backends -join ',') $backends 'Studio declared audio backends'
    $map=@{}
    foreach ($f in $manifest.files) { $map.Add($f.path,$f.sha256.ToLowerInvariant()) }
    foreach ($rel in $paths) {
        if ($rel -ceq $app) { $src='voidcast-studio.exe' }
        elseif ($rel -cmatch '^assets/') { $src=$rel }
        elseif ($rel -cmatch '^(Runtime/voidcast-[^/]+|Licenses/[^/]+)$') { $src=$rel.Split('/')[-1] }
        else { continue }
        Equal $sums[$rel] $map[$src] "Original manifest: $src"
        Equal (ShaPath (LocalPath (Join-Path $origin $src))) $sums[$rel] "Original file: $src"
    }
}

# 仅加载校验过的 WiX DTF。被测应用从不作为程序集加载。
$libs=[ordered]@{
    'Microsoft.Deployment.Compression.dll'='15FB8641247B3B3E2622D208002B0397A4F2B31981E99F3374C3BBF3A96E885C'
    'Microsoft.Deployment.Compression.Cab.dll'='DA63C2DCF3976BC21D565B74DE4A6C5366435B591284490D453329C2075242C8'
    'Microsoft.Deployment.WindowsInstaller.dll'='791DA16B0DF6956E88B04DAB8B543B99DC2ABD9AF24AA25208FE5A0981E811B3'
}
foreach ($item in $libs.GetEnumerator()) {
    $path=LocalPath (Join-Path $WixDir $item.Key)
    Equal (ShaPath $path) $item.Value.ToLowerInvariant() $item.Key
    $a=[Reflection.Assembly]::LoadFrom($path)
    Equal (ShaPath $a.Location) $item.Value.ToLowerInvariant() "Loaded $($item.Key)"
}
function Rows([string]$table) {
    $view=$db.OpenView('SELECT * FROM '+[char]96+$table+[char]96)
    try {
        $view.Execute()
        $cols=@($view.Columns | ForEach-Object { $_.Name })
        while ($null -ne ($record=$view.Fetch())) {
            try {
                $row=@{}
                foreach ($col in $cols) { $row[$col]=$record.GetString($col) }
                [pscustomobject]$row
            } finally { $record.Dispose() }
        }
    } finally { $view.Dispose() }
}
function LongName([string]$value) {
    Require ($value -cnotmatch '[:\\/\[\]]' -and $value -notmatch '\|.*\|') "Malformed MSI name: $value"
    ($value -split '\|')[-1]
}
function CheckColumns($row,$fields,[string]$label) {
    foreach ($key in $fields.Keys) { Equal $row.$key $fields[$key] "$label.$key" }
}
function DirId([string]$parentPath) {
    if (!$parentPath) { return 'INSTALLDIR' }
    Require $dirs.ContainsKey($parentPath) "Unknown parent $parentPath"
    $dirs[$parentPath]
}
function ParentId([string]$rel) {
    if (!$rel.Contains('/')) { return 'INSTALLDIR' }
    DirId ($rel.Substring(0,$rel.LastIndexOf('/')))
}
$db=[Microsoft.Deployment.WindowsInstaller.Database]::new($msi,[Microsoft.Deployment.WindowsInstaller.DatabaseOpenMode]::ReadOnly)
try {
    Require ($product.PackageCode -cmatch '^\{[A-F0-9]{8}(-[A-F0-9]{4}){3}-[A-F0-9]{12}\}$') 'MSI package code'
    Require (($product.PackageCode -cne $code) -and ($product.PackageCode -cne $upgrade)) 'Distinct MSI package code'
    CheckColumns $db.SummaryInfo @{RevisionNumber=$product.PackageCode;Template='x64;2052';WordCount=10;CodePage=936;PageCount=500;Author='VoidCast';Subject=$name} 'Summary'
    $tables=@('_Validation','AdminExecuteSequence','AdminUISequence','AdvtExecuteSequence','Component','Directory',
        'Feature','FeatureComponents','File','Icon','InstallExecuteSequence','InstallUISequence','LaunchCondition',
        'Media','Property','MsiFileHash','Registry','RemoveFile','Shortcut','Upgrade')
    $tables+=@('AppSearch','RegLocator','Signature')
    SameSet ((Rows '_Tables').Name) $tables 'MSI table allowlist (no CustomAction, Binary or external launch)'
    $properties=@{
        UpgradeCode=$upgrade;ARPPRODUCTICON='VoidCast.ico';ARPNOMODIFY=1;ARPNOREPAIR=1;MSIRESTARTMANAGERCONTROL='Disable'
        REBOOT='ReallySuppress';Manufacturer='VoidCast';ProductCode=$code;ProductLanguage=2052;ProductName=$name;ProductVersion=$version
        SecureCustomProperties='WIX_DOWNGRADE_DETECTED;WIX_UPGRADE_DETECTED'
    }
    $properties.VCDESKTOP='1'
    if ($startupOption) {
        $properties.VCSTARTUP='0'
        $properties.SecureCustomProperties='VCSTARTUP;'+$properties.SecureCustomProperties
    }
    $properties.SecureCustomProperties='INSTALLDIR;VCDESKTOP;'+$properties.SecureCustomProperties
    $searches=@(Rows AppSearch)
    $locators=@(Rows RegLocator)
    Equal $searches.Count 1 'Single AppSearch'
    Equal $locators.Count 1 'Single RegLocator'
    Equal @(Rows Signature).Count 0 'No file search'
    CheckColumns $searches[0] @{Property='INSTALLDIR';Signature_='ExistingInstall'} 'Restore prior user path'
    CheckColumns $locators[0] @{Signature_='ExistingInstall';Root=1;Key=$reg;Name='Location';Type=18} 'HKCU 64-bit raw path'
    if ($Qa) {
        $properties.VCTESTROOT=$product.TestRoot
        $properties.ARPSYSTEMCOMPONENT=1
    }
    $props=@(Rows Property)
    SameSet $props.Property $properties.Keys 'MSI property names (single user)'
    foreach ($r in $props) { Equal $r.Value $properties[$r.Property] $r.Property }
    $common='CostInitialize:800 FileCost:900 CostFinalize:1000'
    $pre='FindRelatedProducts:25 LaunchConditions:100 ValidateProductID:700'
    # WiX 3 assigns the slot immediately before CostInitialize (800).
    $pre+=' AppSearch:799'
    $tx='InstallValidate:1400 InstallInitialize:1500 InstallFinalize:6600'
    $publish='CreateShortcuts:4500 PublishFeatures:6300 PublishProduct:6400'
    $sequences=@{
        AdminExecuteSequence="$common $tx InstallAdminPackage:3900 InstallFiles:4000"
        AdminUISequence="$common ExecuteAction:1300"
        AdvtExecuteSequence="CostInitialize:800 CostFinalize:1000 $tx $publish"
        InstallUISequence="$common $pre ExecuteAction:1300"
        InstallExecuteSequence="$common $pre $tx $publish RemoveExistingProducts:1501 ProcessComponents:1600 UnpublishFeatures:1800 RemoveRegistryValues:2600 RemoveShortcuts:3200 RemoveFiles:3500 InstallFiles:4000 WriteRegistryValues:5000 RegisterUser:6000 RegisterProduct:6100"
    }
    foreach ($table in $sequences.Keys) {
        $actual=@(foreach ($r in (Rows $table)) {
            $expectedCondition=if ($r.Action -ceq 'AppSearch') { 'NOT INSTALLDIR' } else { '' }
            Equal $r.Condition $expectedCondition "$table.$($r.Action) condition"
            $r.Action+':'+$r.Sequence
        })
        SameSet $actual ($sequences[$table].Split(' ')) $table
    }
    $upgrades=@(Rows Upgrade)
    SameSet $upgrades.ActionProperty @('WIX_UPGRADE_DETECTED','WIX_DOWNGRADE_DETECTED') 'Upgrade rows'
    foreach ($r in $upgrades) {
        CheckColumns $r @{UpgradeCode=$upgrade;Language='';Remove=''} 'Upgrade family'
        if ($r.ActionProperty -ceq 'WIX_UPGRADE_DETECTED') {
            CheckColumns $r @{VersionMax=$version;VersionMin='';Attributes=0} 'Upgrade'
        } else { CheckColumns $r @{VersionMax='';VersionMin=$version;Attributes=2} 'Downgrade' }
    }
    $conditions=@(Rows LaunchCondition)
    Equal $conditions.Count 1 'Launch conditions'
    CheckColumns $conditions[0] @{Condition='NOT WIX_DOWNGRADE_DETECTED';Description='已安装更高版本。'} 'Block older builds'
    $features=@(Rows Feature)
    Equal $features.Count 1 'Single feature'
    CheckColumns $features[0] @{Feature='Client';Title=$name;Feature_Parent='';Level=1;Attributes=16} 'Feature'
    $tree=@{TARGETDIR=@('','SourceDir');LocalAppDataFolder=@('TARGETDIR','.');Vendor=@('UserPrograms','VoidCast');INSTALLDIR=@('Vendor',$Edition)}
    $desktop='DesktopFolder'
    $local='LocalAppDataFolder'
    $menu='ProgramMenuFolder'
    if ($Qa) {
        $desktop='TestDesktop'
        $local='TestLocal'
        $menu='TestMenu'
        $tree.VCTESTROOT=@('LocalAppDataFolder','TestOnly')
        $tree.TestLocal=@('VCTESTROOT','Local')
        $tree.TestDesktop=@('VCTESTROOT','Desktop')
        if ($startupOption) { $tree.TestStartup=@('VCTESTROOT','Startup') }
        $tree.TestMenu=@('VCTESTROOT','Menu')
    } else {
        $tree.DesktopFolder=@('TARGETDIR','.')
        if ($startupOption) { $tree.StartupFolder=@('TARGETDIR','.') }
        $tree.ProgramMenuFolder=@('TARGETDIR','.')
    }
    $tree.UserPrograms=@($local,'Programs')
    $tree.ClientMenu=@($menu,$base)
    foreach ($d in $dirs.Keys) { $tree.Add($dirs[$d],@((ParentId $d),$d.Split('/')[-1])) }
    $dirRows=@(Rows Directory)
    SameSet $dirRows.Directory $tree.Keys 'Directory allowlist'
    foreach ($r in $dirRows) {
        $id=$r.Directory
        Equal $r.Directory_Parent $tree[$id][0] "Directory $id parent"
        Equal (LongName $r.DefaultDir) $tree[$id][1] "Directory $id name"
    }
    $cidMap=@{}
    $fidMap=@{}
    $labels=$paths+@('shortcuts','desktop')
    if ($startupOption) { $labels+='startup' }
    foreach ($rel in $labels) {
        $tag=Id24 $rel
        $cidMap.Add(('C'+$tag),$rel)
        if ($rel -cnotin 'shortcuts','desktop','startup') { $fidMap.Add(('F'+$tag),$rel) }
    }
    $components=@(Rows Component)
    $registry=@(Rows Registry)
    $bindings=@(Rows FeatureComponents)
    SameSet $components.Component $cidMap.Keys 'Components'
    $shortcutsId='C'+(Id24 'shortcuts')
    $deskId='C'+(Id24 'desktop')
    $regValues=@{Location='[INSTALLDIR]';Desktop='[VCDESKTOP]'}
    if ($startupOption) {
        $startupId='C'+(Id24 'startup')
        $regValues.Startup='[VCSTARTUP]'
    }
    SameSet $registry.Name (@($cidMap.Keys)+@($regValues.Keys)) 'Registry values'
    SameSet $bindings.Component_ $cidMap.Keys 'Feature bindings'
    $keyPaths=@{}
    foreach ($r in $registry) {
        if ($regValues.ContainsKey($r.Name)) {
            CheckColumns $r @{Root=1;Key=$reg;Value=$regValues[$r.Name];Component_=$shortcutsId} "HKCU $($r.Name)"
            continue
        }
        CheckColumns $r @{Root=1;Key=$reg;Name=$r.Component_;Value='#1'} 'HKCU key path'
        $keyPaths.Add($r.Component_,$r.Registry)
    }
    foreach ($r in $components) {
        $rel=$cidMap[$r.Component]
        $attrs=260
        $condition=''
        if ($rel -ceq 'desktop') { $attrs=324; $condition='VCDESKTOP = "1"' }
        if ($rel -ceq 'startup') { $attrs=324; $condition='VCSTARTUP = "1"' }
        CheckColumns $r @{Directory_=(ParentId $rel);ComponentId=(IdGuid "$identity|$rel");Attributes=$attrs;
            Condition=$condition;KeyPath=$keyPaths[$r.Component]} "Component $rel"
    }
    foreach ($r in $bindings) { Equal $r.Feature_ 'Client' 'Single feature binding' }
    $remove=@(Rows RemoveFile)
    $removable=@($tree.Keys | Where-Object { $_ -notin @('TARGETDIR','LocalAppDataFolder','ProgramMenuFolder','DesktopFolder','StartupFolder') })
    SameSet $remove.DirProperty $removable 'Uninstall empty directories'
    foreach ($r in $remove) {
        CheckColumns $r @{FileName='';Component_=$shortcutsId;InstallMode=2;FileKey=('Rm'+$r.DirProperty)} 'Remove empty directory only'
    }
    $links=@{
        DesktopLaunch=@($desktop,$base,$app,'')
        MenuLaunch=@('ClientMenu',$base,$app,'')
        Practice0=@('ClientMenu','随拍光球',$app,'"--practice=[INSTALLDIR]Lessons\随拍光球\随拍光球.voidshow"')
        Practice1=@('ClientMenu','潮汐练习室',$app,'"--practice=[INSTALLDIR]Lessons\潮汐练习室\潮汐练习室.voidshow"')
        QuickStart=@('ClientMenu','使用指南','使用指南.txt','')
    }
    $descriptions=@{
        DesktopLaunch="打开 $base"; MenuLaunch="打开 $base"
        Practice0='打开练习工程：随拍光球'; Practice1='打开练习工程：潮汐练习室'
        QuickStart='打开使用指南'
    }
    if ($startupOption) {
        $startupFolder=if ($Qa) { 'TestStartup' } else { 'StartupFolder' }
        $links.StartupLaunch=@($startupFolder,$base,$app,'')
        $descriptions.StartupLaunch="登录时打开 $base"
    }
    $shortcuts=@(Rows Shortcut)
    SameSet $shortcuts.Shortcut $links.Keys 'Shell links allowlist'
    foreach ($r in $shortcuts) {
        $id=$r.Shortcut
        $where,$label,$target,$arguments=$links[$id]
        Equal (LongName $r.Name) $label "Shortcut $id name"
        $owner=if ($id -ceq 'DesktopLaunch') { $deskId } elseif ($id -ceq 'StartupLaunch') { $startupId } else { $shortcutsId }
        CheckColumns $r @{Directory_=$where;Target=('[INSTALLDIR]'+$target);Arguments=$arguments;Component_=$owner;
            Description=$descriptions[$id];WkDir='INSTALLDIR';Hotkey='';ShowCmd='';DisplayResourceDLL='';DisplayResourceId='';DescriptionResourceDLL='';DescriptionResourceId=''} "Shortcut $id"
        if ($target -ceq $app) { CheckColumns $r @{Icon_='VoidCast.ico';IconIndex=0} "Shortcut $id icon" }
        else { CheckColumns $r @{Icon_='';IconIndex=''} "Document $id icon" }
    }
    $files=@(Rows File)
    SameSet $files.File $fidMap.Keys 'MSI files'
    SameSet $files.Sequence (1..$paths.Count) 'MSI sequence numbers'
    $bySequence=@{}
    foreach ($r in $files) {
        $rel=$fidMap[$r.File]
        Equal (LongName $r.FileName) $rel.Split('/')[-1] "MSI file $rel name"
        CheckColumns $r @{Component_=('C'+(Id24 $rel));FileSize=$sizes[$rel];Attributes=512} "File $rel"
        $bySequence.Add([int]$r.Sequence,$r.File)
    }
    $media=@(Rows Media | Sort-Object { [int]$_.DiskId })
    $cabFiles=@{}
    $last=0
    foreach ($r in $media) {
        $disk=$cabFiles.Count+1
        $cab="cab$disk.cab"
        CheckColumns $r @{DiskId=$disk;Cabinet=('#'+$cab);Source='';VolumeLabel='';DiskPrompt=''} "Embedded CAB $disk"
        $end=[int]$r.LastSequence
        Require ($end -gt $last -and $end -le $files.Count) "CAB sequence: $disk"
        $cabFiles[$cab]=@(for ($i=$last+1;$i -le $end;$i++) { $bySequence[$i] })
        $last=$end
    }
    Equal $last $paths.Count 'CAB coverage'

    # DTF 只读读取每个内嵌 CAB；先核对成员、目录归属和大小，再在内存中逐个解压比对 SHA-256。
    $summaryName=[string][char]5+'SummaryInformation'
    $iconName='Icon.VoidCast.ico'
    $streams=@($db.ExecuteQuery('SELECT `Name` FROM `_Streams`'))
    SameSet $streams (@($cabFiles.Keys)+@($iconName,$summaryName)) 'MSI embedded streams'
    $view=$db.OpenView('SELECT `Name`,`Data` FROM `_Streams`')
    $verified=0
    try {
        $view.Execute()
        while ($null -ne ($record=$view.Fetch())) {
            $src=$null
            $mem=$null
            $cabEngine=$null
            try {
                $k=$record.GetString(1)
                if ($k -ceq $summaryName) { continue }
                $src=$record.GetStream(2)
                if ($k -ceq $iconName) {
                    Equal (ShaStream $src) $sums['assets/brand/voidcast-icon.ico'] 'MSI icon'
                    continue
                }
                Require ($src.Length -gt 0 -and $src.Length -le 512MB) "CAB byte size $k"
                $mem=[IO.MemoryStream]::new([int]$src.Length)
                $src.CopyTo($mem)
                $mem.Position=0
                $cabEngine=[Microsoft.Deployment.Compression.Cab.CabEngine]::new()
                $cabEngine.UseTempFiles=$false
                $infos=@($cabEngine.GetFileInfo([IO.Stream]$mem))
                SameSet $infos.Name $cabFiles[$k] "CAB $k members"
                foreach ($info in $infos) {
                    $fid=$info.Name
                    $rel=$fidMap[$fid]
                    Equal $info.Length $sizes[$rel] "CAB file $rel size"
                    $mem.Position=0
                    $output=$cabEngine.Unpack([IO.Stream]$mem,[string]$fid)
                    try {
                        $output.Position=0
                        Equal $output.Length $sizes[$rel] "Uncompressed length: $rel"
                        Equal (ShaStream $output) $sums[$rel] "CAB file $rel SHA256"
                        $verified++
                    } finally { $output.Dispose() }
                }
            } finally {
                if ($cabEngine) { $cabEngine.Dispose() }
                if ($mem) { $mem.Dispose() }
                if ($src) { $src.Dispose() }
                $record.Dispose()
            }
        }
    } finally { $view.Dispose() }
    Equal $verified $paths.Count 'Verified payload count'
} finally { $db.Dispose() }
[pscustomobject][ordered]@{
    Status='PASS - static, read-only'; Product=$name; Version=$version; TestOnly=[bool]$Qa
    Scope=if($Qa){'perUser - isolated test folders'}else{'perUser - LocalAppData by default'}
    RememberLocationHKCU=$true; OptionalDesktopShortcut=$true; OptionalStartupShortcut=$startupOption
    AppSearch='NOT INSTALLDIR at 799 (UI and Execute)'; HostPracticeButton=$false
    StartMenuLessons=2; NdiRuntimeInstaller=$bundledNdi
    FileCheck=if ($startupOption) { 'Exclusive open; menu, desktop, startup, destination recheck' } else { 'Exclusive open; menu, desktop, destination recheck' }
    SetupAndStudio='x64 PE32+ WindowsGui'; SetupPrivilege='asInvoker'
    ProductCode=$code; UpgradeCode=$upgrade; PackageCode=$product.PackageCode; VerifiedBuildJson=[bool]$hasReport
    OriginCompared=[bool]$StudioDir; SetupSHA256=$setupSha; EmbeddedAndExternalMsiSHA256=$msiSha
    StudioSHA256=$sums[$app]; InstalledBytes=$total; CabFiles=$cabFiles.Count; FilesHashMatched=$verified
    Shortcuts=($links.Keys | Sort-Object) -join ', '; CustomActions=0; Scripts=0
}
