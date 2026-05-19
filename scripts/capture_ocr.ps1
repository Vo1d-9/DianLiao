param(
  [AllowEmptyString()]
  [string]$WindowTitle = "",
  [int]$Left = 0,
  [int]$Top = 0,
  [int]$Right = 0,
  [int]$Bottom = 0
)

$utf8NoBom = New-Object System.Text.UTF8Encoding $false
[Console]::OutputEncoding = $utf8NoBom
$OutputEncoding = $utf8NoBom
$ProgressPreference = "SilentlyContinue"
$WarningPreference = "SilentlyContinue"
$InformationPreference = "SilentlyContinue"

Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Runtime.WindowsRuntime

[void][Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
[void][Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
[void][Windows.Graphics.Imaging.SoftwareBitmap, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
[void][Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]
[void][Windows.Media.Ocr.OcrResult, Windows.Foundation, ContentType = WindowsRuntime]

function Await-WinRt {
  param(
    [Parameter(Mandatory = $true)]
    [object]$AsyncOperation,
    [Parameter(Mandatory = $true)]
    [type]$ResultType
  )

  $method = [System.WindowsRuntimeSystemExtensions].GetMethods() |
    Where-Object {
      $parameters = $_.GetParameters()
      $_.Name -eq "AsTask" -and
      $_.IsGenericMethod -and
      $_.GetGenericArguments().Count -eq 1 -and
      $parameters.Count -eq 1 -and
      $parameters[0].ParameterType.ToString().StartsWith("Windows.Foundation.IAsyncOperation")
    } |
    Select-Object -First 1

  if ($null -eq $method) {
    throw "Could not resolve WinRT AsTask helper."
  }

  $task = $method.MakeGenericMethod($ResultType).Invoke($null, @($AsyncOperation))
  $task.Wait()
  return $task.Result
}

function Get-WindowElement {
  if ([string]::IsNullOrWhiteSpace($WindowTitle)) {
    return $null
  }

  $root = [System.Windows.Automation.AutomationElement]::RootElement
  $exactCondition = New-Object System.Windows.Automation.PropertyCondition(
    [System.Windows.Automation.AutomationElement]::NameProperty,
    $WindowTitle
  )
  $exact = $root.FindFirst([System.Windows.Automation.TreeScope]::Children, $exactCondition)
  if ($null -ne $exact) {
    return $exact
  }

  $walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
  $child = $walker.GetFirstChild($root)
  while ($null -ne $child) {
    $name = $child.Current.Name
    if (-not [string]::IsNullOrWhiteSpace($name) -and $name.Contains($WindowTitle)) {
      return $child
    }
    $child = $walker.GetNextSibling($child)
  }

  return $null
}

function Save-WindowScreenshot {
  param(
    [System.Windows.Automation.AutomationElement]$WindowElement,
    [int]$Left = 0,
    [int]$Top = 0,
    [int]$Right = 0,
    [int]$Bottom = 0,
    [switch]$SkipChatCrop
  )

  if ($null -ne $WindowElement) {
    $rect = $WindowElement.Current.BoundingRectangle
    $captureLeft = [Math]::Max(0, [int][Math]::Floor($rect.Left))
    $captureTop = [Math]::Max(0, [int][Math]::Floor($rect.Top))
    $width = [Math]::Max(1, [int][Math]::Ceiling($rect.Width))
    $height = [Math]::Max(1, [int][Math]::Ceiling($rect.Height))
  } else {
    if ($Right -le $Left -or $Bottom -le $Top) {
      throw "Cannot capture OCR screenshot because both window title and valid bounds are unavailable."
    }
    $captureLeft = [Math]::Max(0, $Left)
    $captureTop = [Math]::Max(0, $Top)
    $width = [Math]::Max(1, $Right - $Left)
    $height = [Math]::Max(1, $Bottom - $Top)
  }

  # Heuristic crop for desktop chat apps: remove contact list, header, input box, and right info panel.
  if (-not $SkipChatCrop -and $width -gt 760 -and $height -gt 420) {
    $cropLeft = [int][Math]::Floor($width * 0.26)
    $cropTop = [int][Math]::Floor($height * 0.10)
    $cropRight = [int][Math]::Ceiling($width * 0.86)
    $cropBottom = [int][Math]::Ceiling($height * 0.84)

    $captureLeft += $cropLeft
    $captureTop += $cropTop
    $width = [Math]::Max(1, $cropRight - $cropLeft)
    $height = [Math]::Max(1, $cropBottom - $cropTop)
  }

  $bitmap = New-Object System.Drawing.Bitmap $width, $height
  $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
  $graphics.CopyFromScreen($captureLeft, $captureTop, 0, 0, $bitmap.Size)

  $path = Join-Path $env:TEMP ("goal-chat-agent-ocr-{0}.png" -f ([Guid]::NewGuid().ToString("N")))
  $bitmap.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  $graphics.Dispose()
  $bitmap.Dispose()

  return [PSCustomObject]@{
    Path = $path
    Width = $width
    Height = $height
  }
}

function Is-PlausibleLine {
  param([string]$Text)

  if ([string]::IsNullOrWhiteSpace($Text)) {
    return $false
  }

  $trimmed = ($Text -replace "\s+", " ").Trim()
  if ($trimmed.Length -lt 2) {
    return $false
  }

  $blocked = @(
    "QQ", "Tencent QQ", "WeChat", "Search", "Find", "Send", "Voice", "Video", "More",
    "Group Notice", "Chat Settings", "Message History",
    ([string]([char]0x5FAE) + [string]([char]0x4FE1)),
    ([string]([char]0x804A) + [string]([char]0x5929) + [string]([char]0x4FE1) + [string]([char]0x606F)),
    ([string]([char]0x53D1) + [string]([char]0x9001)),
    ([string]([char]0x8868) + [string]([char]0x60C5)),
    ([string]([char]0x8BED) + [string]([char]0x97F3)),
    ([string]([char]0x56FE) + [string]([char]0x7247)),
    ([string]([char]0x6587) + [string]([char]0x4EF6))
  )

  foreach ($item in $blocked) {
    if ($trimmed -eq $item) {
      return $false
    }
  }

  return $true
}

function Get-OcrDebugDirectory {
  if ([string]::IsNullOrWhiteSpace($env:CHAT_AGENT_OCR_DEBUG)) {
    return $null
  }

  $debugDir = Join-Path $env:TEMP "goal-chat-agent-ocr-debug"
  New-Item -ItemType Directory -Force -Path $debugDir | Out-Null
  return $debugDir
}

function Copy-DebugImage {
  param(
    [string]$SourcePath,
    [string]$Label
  )

  $debugDir = Get-OcrDebugDirectory
  if ($null -eq $debugDir) {
    return $null
  }

  $target = Join-Path $debugDir ("{0}-{1}.png" -f $Label, ([DateTimeOffset]::Now.ToUnixTimeMilliseconds()))
  Copy-Item -LiteralPath $SourcePath -Destination $target -Force
  return $target
}

function Get-TextQuality {
  param([string]$Text)

  $trimmed = ($Text -replace "\s+", " ").Trim()
  if ([string]::IsNullOrWhiteSpace($trimmed)) {
    return 0.0
  }

  $chars = $trimmed.ToCharArray()
  $useful = 0
  $bad = 0
  foreach ($ch in $chars) {
    $code = [int][char]$ch
    if (($code -ge 0x4E00 -and $code -le 0x9FFF) -or
        ($code -ge 0x3040 -and $code -le 0x30FF) -or
        ($code -ge 0xAC00 -and $code -le 0xD7AF) -or
        ($code -ge 0x41 -and $code -le 0x5A) -or
        ($code -ge 0x61 -and $code -le 0x7A) -or
        ($code -ge 0x30 -and $code -le 0x39) -or
        ($code -ge 0x20 -and $code -le 0x2F) -or
        ($code -ge 0x3A -and $code -le 0x40) -or
        ($code -ge 0x5B -and $code -le 0x60) -or
        ($code -ge 0x3000 -and $code -le 0x303F) -or
        ($code -ge 0xFF00 -and $code -le 0xFFEF)) {
      $useful++
    } else {
      $bad++
    }
  }

  if ($chars.Length -eq 0) {
    return 0.0
  }

  return [Math]::Max(0.0, [Math]::Min(1.0, ($useful - ($bad * 1.5)) / $chars.Length))
}

function Get-LineBounds {
  param([object]$Line)

  $left = [double]::PositiveInfinity
  $top = [double]::PositiveInfinity
  $right = 0.0
  $bottom = 0.0

  foreach ($word in $Line.Words) {
    $rect = $word.BoundingRect
    $left = [Math]::Min($left, $rect.X)
    $top = [Math]::Min($top, $rect.Y)
    $right = [Math]::Max($right, $rect.X + $rect.Width)
    $bottom = [Math]::Max($bottom, $rect.Y + $rect.Height)
  }

  if ([double]::IsPositiveInfinity($left)) {
    return $null
  }

  return [PSCustomObject]@{
    Left = $left
    Top = $top
    Right = $right
    Bottom = $bottom
  }
}

function Get-SpeakerFromBounds {
  param(
    [double]$Left,
    [double]$Right,
    [int]$ImageWidth
  )

  $centerX = ($Left + $Right) / 2
  if ($centerX -gt ($ImageWidth * 0.62)) {
    return "self"
  }
  if ($centerX -lt ($ImageWidth * 0.48)) {
    return "other"
  }
  return "unknown"
}

function Invoke-RapidOcrImage {
  param([string]$ImagePath)

  $provider = Join-Path $PSScriptRoot "rapid_ocr.py"
  if (-not (Test-Path -LiteralPath $provider)) {
    return @()
  }

  $commands = @(
    @{ Command = "python"; Args = @($provider, $ImagePath) },
    @{ Command = "py"; Args = @("-3", $provider, $ImagePath) }
  )

  foreach ($entry in $commands) {
    try {
      $argumentList = @($entry.Args)
      $output = & $entry.Command @argumentList 2>$null
      if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($output)) {
        continue
      }

      $payload = $output | ConvertFrom-Json
      if ($null -ne $payload.lines) {
        return @($payload.lines)
      }
    } catch {
    }
  }

  return @()
}

function Invoke-WindowsOcrImage {
  param([string]$ImagePath)

  $storageFile = Await-WinRt `
    -AsyncOperation ([Windows.Storage.StorageFile]::GetFileFromPathAsync($ImagePath)) `
    -ResultType ([Windows.Storage.StorageFile])

  $stream = Await-WinRt `
    -AsyncOperation ($storageFile.OpenReadAsync()) `
    -ResultType ([Windows.Storage.Streams.IRandomAccessStreamWithContentType])

  try {
    $decoder = Await-WinRt `
      -AsyncOperation ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) `
      -ResultType ([Windows.Graphics.Imaging.BitmapDecoder])

    $softwareBitmap = Await-WinRt `
      -AsyncOperation ($decoder.GetSoftwareBitmapAsync()) `
      -ResultType ([Windows.Graphics.Imaging.SoftwareBitmap])

    $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
    if ($null -eq $engine) {
      throw "Windows OCR engine is not available for current user languages."
    }

    $ocrResult = Await-WinRt `
      -AsyncOperation ($engine.RecognizeAsync($softwareBitmap)) `
      -ResultType ([Windows.Media.Ocr.OcrResult])

    $lines = @()
    foreach ($line in $ocrResult.Lines) {
      $text = ($line.Text -replace "\s+", " ").Trim()
      if (-not (Is-PlausibleLine -Text $text)) {
        continue
      }

      $bounds = Get-LineBounds -Line $line
      if ($null -eq $bounds) {
        continue
      }

      $quality = Get-TextQuality -Text $text
      if ($quality -lt 0.45) {
        continue
      }

      $lines += [PSCustomObject]@{
        text = $text
        confidence = $quality
        left = $bounds.Left
        top = $bounds.Top
        right = $bounds.Right
        bottom = $bounds.Bottom
      }
    }

    return $lines
  } finally {
    if ($null -ne $stream) {
      $stream.Dispose()
    }
  }
}

function Invoke-OcrImage {
  param([string]$ImagePath)

  $rapidLines = Invoke-RapidOcrImage -ImagePath $ImagePath
  if ($rapidLines.Count -gt 0) {
    return [PSCustomObject]@{
      Provider = "RapidOCR"
      Lines = $rapidLines
    }
  }

  return [PSCustomObject]@{
    Provider = "Windows OCR"
    Lines = @(Invoke-WindowsOcrImage -ImagePath $ImagePath)
  }
}

function Test-BubblePixel {
  param([System.Drawing.Color]$Color)

  $r = [int]$Color.R
  $g = [int]$Color.G
  $b = [int]$Color.B

  $whiteBubble = $r -ge 248 -and $g -ge 248 -and $b -ge 248
  $greenBubble = $g -ge 165 -and $r -ge 80 -and $r -le 220 -and $b -ge 40 -and $b -le 190 -and ($g - $r) -ge 18 -and ($g - $b) -ge 35

  return $whiteBubble -or $greenBubble
}

function Get-BubbleRegions {
  param(
    [string]$ImagePath,
    [int]$ImageWidth,
    [int]$ImageHeight
  )

  $bitmap = New-Object System.Drawing.Bitmap $ImagePath
  try {
    $sample = 4
    $gridWidth = [int][Math]::Ceiling($ImageWidth / $sample)
    $gridHeight = [int][Math]::Ceiling($ImageHeight / $sample)
    $mask = New-Object 'bool[,]' $gridWidth, $gridHeight
    $visited = New-Object 'bool[,]' $gridWidth, $gridHeight

    for ($gy = 0; $gy -lt $gridHeight; $gy++) {
      $py = [Math]::Min($ImageHeight - 1, $gy * $sample)
      for ($gx = 0; $gx -lt $gridWidth; $gx++) {
        $px = [Math]::Min($ImageWidth - 1, $gx * $sample)
        $mask[$gx, $gy] = Test-BubblePixel -Color $bitmap.GetPixel($px, $py)
      }
    }

    $regions = @()
    for ($startY = 0; $startY -lt $gridHeight; $startY++) {
      for ($startX = 0; $startX -lt $gridWidth; $startX++) {
        if (-not $mask[$startX, $startY] -or $visited[$startX, $startY]) {
          continue
        }

        $queueX = New-Object System.Collections.Generic.Queue[int]
        $queueY = New-Object System.Collections.Generic.Queue[int]
        $queueX.Enqueue($startX)
        $queueY.Enqueue($startY)
        $visited[$startX, $startY] = $true

        $minX = $startX
        $maxX = $startX
        $minY = $startY
        $maxY = $startY
        $count = 0

        while ($queueX.Count -gt 0) {
          $x = $queueX.Dequeue()
          $y = $queueY.Dequeue()
          $count++
          $minX = [Math]::Min($minX, $x)
          $maxX = [Math]::Max($maxX, $x)
          $minY = [Math]::Min($minY, $y)
          $maxY = [Math]::Max($maxY, $y)

          $neighbors = @(
            ,@(($x + 1), $y),
            ,@(($x - 1), $y),
            ,@($x, ($y + 1)),
            ,@($x, ($y - 1))
          )

          foreach ($neighbor in $neighbors) {
            $nx = $neighbor[0]
            $ny = $neighbor[1]
            if ($nx -lt 0 -or $ny -lt 0 -or $nx -ge $gridWidth -or $ny -ge $gridHeight) {
              continue
            }
            if ($visited[$nx, $ny] -or -not $mask[$nx, $ny]) {
              continue
            }

            $visited[$nx, $ny] = $true
            $queueX.Enqueue($nx)
            $queueY.Enqueue($ny)
          }
        }

        $left = [Math]::Max(0, ($minX * $sample) - 10)
        $top = [Math]::Max(0, ($minY * $sample) - 8)
        $right = [Math]::Min($ImageWidth, (($maxX + 1) * $sample) + 10)
        $bottom = [Math]::Min($ImageHeight, (($maxY + 1) * $sample) + 8)
        $width = $right - $left
        $height = $bottom - $top

        if ($count -lt 12 -or $width -lt 36 -or $height -lt 18) {
          continue
        }
        if ($width -gt ($ImageWidth * 0.78) -or $height -gt ($ImageHeight * 0.42)) {
          continue
        }

        $regions += [PSCustomObject]@{
          Left = [int]$left
          Top = [int]$top
          Right = [int]$right
          Bottom = [int]$bottom
          Area = $count
        }
      }
    }

    return @($regions | Sort-Object Top, Left)
  } finally {
    $bitmap.Dispose()
  }
}

function Save-CropImage {
  param(
    [string]$ImagePath,
    [object]$Region
  )

  $source = New-Object System.Drawing.Bitmap $ImagePath
  try {
    $width = [Math]::Max(1, [int]($Region.Right - $Region.Left))
    $height = [Math]::Max(1, [int]($Region.Bottom - $Region.Top))
    $target = New-Object System.Drawing.Bitmap $width, $height
    $graphics = [System.Drawing.Graphics]::FromImage($target)
    $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $destRect = New-Object System.Drawing.Rectangle -ArgumentList 0, 0, $width, $height
    $srcRect = New-Object System.Drawing.Rectangle -ArgumentList ([int]$Region.Left), ([int]$Region.Top), $width, $height
    $graphics.DrawImage($source, $destRect, $srcRect, [System.Drawing.GraphicsUnit]::Pixel)

    $path = Join-Path $env:TEMP ("goal-chat-agent-bubble-{0}.png" -f ([Guid]::NewGuid().ToString("N")))
    $target.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    return $path
  } finally {
    if ($null -ne $graphics) {
      $graphics.Dispose()
    }
    if ($null -ne $target) {
      $target.Dispose()
    }
    $source.Dispose()
  }
}

function Convert-BubbleToMessage {
  param(
    [object]$Region,
    [array]$Lines,
    [int]$ImageWidth
  )

  $validLines = @(
    $Lines |
      Where-Object { $null -ne $_ -and (Is-PlausibleLine -Text $_.text) } |
      Sort-Object top, left
  )
  if ($validLines.Count -eq 0) {
    return $null
  }

  $text = (($validLines | ForEach-Object { ($_.text -replace "\s+", " ").Trim() }) -join " ").Trim()
  if (-not (Is-PlausibleLine -Text $text)) {
    return $null
  }

  $confidence = (
    $validLines |
      ForEach-Object { [double]$_.confidence } |
      Measure-Object -Average
  ).Average
  if ($null -eq $confidence) {
    $confidence = Get-TextQuality -Text $text
  }

  $speaker = Get-SpeakerFromBounds -Left $Region.Left -Right $Region.Right -ImageWidth $ImageWidth
  return [PSCustomObject]@{
    speaker = $speaker
    text = $text
    confidence = if ($speaker -eq "unknown") { [Math]::Min(0.70, $confidence) } else { [Math]::Min(0.88, $confidence) }
    left = $Region.Left
    top = $Region.Top
    right = $Region.Right
    bottom = $Region.Bottom
  }
}

function Get-LinesInBubbleRegion {
  param(
    [object]$Region,
    [array]$Lines
  )

  $matched = @()
  foreach ($line in $Lines) {
    if ($null -eq $line.left -or $null -eq $line.right -or $null -eq $line.top -or $null -eq $line.bottom) {
      continue
    }

    $centerX = ([double]$line.left + [double]$line.right) / 2
    $centerY = ([double]$line.top + [double]$line.bottom) / 2
    if ($centerX -ge $Region.Left -and
        $centerX -le $Region.Right -and
        $centerY -ge $Region.Top -and
        $centerY -le $Region.Bottom) {
      $matched += $line
    }
  }

  return $matched
}

function Convert-LinesToMessages {
  param(
    [array]$Lines,
    [int]$ImageWidth
  )

  $messages = @()
  foreach ($line in $Lines) {
    $text = ($line.text -replace "\s+", " ").Trim()
    if (-not (Is-PlausibleLine -Text $text)) {
      continue
    }

    $quality = if ($null -ne $line.confidence) { [double]$line.confidence } else { Get-TextQuality -Text $text }
    if ($quality -lt 0.45) {
      continue
    }

    $speaker = Get-SpeakerFromBounds -Left ([double]$line.left) -Right ([double]$line.right) -ImageWidth $ImageWidth
    $messages += [PSCustomObject]@{
      speaker = $speaker
      text = $text
      confidence = if ($speaker -eq "unknown") { [Math]::Min(0.55, $quality) } else { [Math]::Min(0.72, $quality) }
      left = [double]$line.left
      top = [double]$line.top
      right = [double]$line.right
      bottom = [double]$line.bottom
    }
  }
  return $messages
}

function Invoke-ScreenshotOcrPass {
  param(
    [object]$Screenshot,
    [string]$Label
  )

  $debugImage = Copy-DebugImage -SourcePath $Screenshot.Path -Label $Label
  $messages = @()
  $providers = New-Object System.Collections.Generic.HashSet[string]
  $bubbleRegions = @(Get-BubbleRegions -ImagePath $Screenshot.Path -ImageWidth $Screenshot.Width -ImageHeight $Screenshot.Height)
  $ocr = Invoke-OcrImage -ImagePath $Screenshot.Path
  [void]$providers.Add($ocr.Provider)
  $ocrLines = @($ocr.Lines)

  foreach ($region in $bubbleRegions) {
    $regionLines = @(Get-LinesInBubbleRegion -Region $region -Lines $ocrLines)
    $message = Convert-BubbleToMessage -Region $region -Lines $regionLines -ImageWidth $Screenshot.Width
    if ($null -ne $message) {
      $messages += $message
    }
  }

  $lineFallbackMessages = @(Convert-LinesToMessages -Lines $ocrLines -ImageWidth $Screenshot.Width)
  if ($messages.Count -eq 0) {
    $messages = $lineFallbackMessages
  }

  if ($messages.Count -eq 0 -and $ocrLines.Count -gt 0) {
    $messages = @(
      $ocrLines |
        Sort-Object top, left |
        Where-Object { Is-PlausibleLine -Text (($_.text -replace "\s+", " ").Trim()) } |
        ForEach-Object {
          $text = ($_.text -replace "\s+", " ").Trim()
          $speaker = Get-SpeakerFromBounds -Left ([double]$_.left) -Right ([double]$_.right) -ImageWidth $Screenshot.Width
          [PSCustomObject]@{
            speaker = $speaker
            text = $text
            confidence = if ($null -ne $_.confidence) { [Math]::Min(0.50, [double]$_.confidence) } else { 0.45 }
            left = [double]$_.left
            top = [double]$_.top
            right = [double]$_.right
            bottom = [double]$_.bottom
          }
        }
    )
  }

  return [PSCustomObject]@{
    Label = $Label
    Messages = @($messages)
    Providers = @($providers)
    BubbleCount = $bubbleRegions.Count
    LineCount = $ocrLines.Count
    DebugImage = $debugImage
  }
}

$windowElement = Get-WindowElement
$screenshot = Save-WindowScreenshot `
  -WindowElement $windowElement `
  -Left $Left `
  -Top $Top `
  -Right $Right `
  -Bottom $Bottom

try {
  $passes = @()
  $cropPass = Invoke-ScreenshotOcrPass -Screenshot $screenshot -Label "chat-crop"
  $passes += $cropPass
  $messages = @($cropPass.Messages)

  if ($messages.Count -eq 0) {
    $fullScreenshot = Save-WindowScreenshot `
      -WindowElement $windowElement `
      -Left $Left `
      -Top $Top `
      -Right $Right `
      -Bottom $Bottom `
      -SkipChatCrop
    try {
      $fullPass = Invoke-ScreenshotOcrPass -Screenshot $fullScreenshot -Label "full-window"
      $passes += $fullPass
      $messages = @($fullPass.Messages)
    } finally {
      Remove-Item -LiteralPath $fullScreenshot.Path -ErrorAction SilentlyContinue
    }
  }

  if ($messages.Count -gt 0) {
    $messages = @(
      $messages |
        Sort-Object top, left |
        Group-Object text, speaker |
        ForEach-Object { $_.Group[0] }
    )
  }

  if ($messages.Count -eq 0) {
    $passSummary = ($passes | ForEach-Object {
      "{0}: provider={1}, bubbles={2}, lines={3}, debug={4}" -f $_.Label, (($_.Providers | Sort-Object) -join ","), $_.BubbleCount, $_.LineCount, $(if ($null -ne $_.DebugImage) { $_.DebugImage } else { "disabled" })
    }) -join " | "
    throw "OCR completed but returned no plausible chat text. Passes: $passSummary"
  }

  $providerText = if ($passes.Count -gt 0) {
    ($passes | ForEach-Object { $_.Providers } | Sort-Object -Unique) -join ", "
  } else {
    "unknown"
  }
  $passWarnings = @($passes | ForEach-Object {
    $debugText = if ($null -ne $_.DebugImage) { "; debug=$($_.DebugImage)" } else { "" }
    "OCR pass $($_.Label): bubbles=$($_.BubbleCount), lines=$($_.LineCount)$debugText"
  })

  [PSCustomObject]@{
    warnings = @(
      "OCR capture uses detected chat bubbles before falling back to the full cropped chat region.",
      ("OCR provider(s): {0}." -f $providerText),
      ("Recognized {0} message item(s)." -f $messages.Count),
      $(if ([string]::IsNullOrWhiteSpace($env:CHAT_AGENT_OCR_DEBUG)) { "Set CHAT_AGENT_OCR_DEBUG=1 to save OCR debug screenshots." } else { "OCR debug screenshots enabled." })
    ) + $passWarnings
    messages = $messages
  } | ConvertTo-Json -Depth 6
} finally {
  Remove-Item -LiteralPath $screenshot.Path -ErrorAction SilentlyContinue
}
