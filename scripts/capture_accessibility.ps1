param(
  [Parameter(Mandatory = $true)]
  [string]$WindowTitle
)

$utf8NoBom = New-Object System.Text.UTF8Encoding $false
[Console]::OutputEncoding = $utf8NoBom
$OutputEncoding = $utf8NoBom

Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName System.Windows.Forms

Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class Win32Native {
  [DllImport("user32.dll")]
  public static extern bool SetForegroundWindow(IntPtr hWnd);
}
"@

function Get-WindowElement {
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

function Activate-Window {
  param([System.Windows.Automation.AutomationElement]$WindowElement)

  try {
    [Win32Native]::SetForegroundWindow($WindowElement.Current.NativeWindowHandle) | Out-Null
    Start-Sleep -Milliseconds 200
  } catch {
  }
}

function Invoke-HistoryScroll {
  param([int]$Times)

  for ($i = 0; $i -lt $Times; $i++) {
    [System.Windows.Forms.SendKeys]::SendWait("{PGUP}")
    Start-Sleep -Milliseconds 150
  }
}

function Get-PatternText {
  param([System.Windows.Automation.AutomationElement]$Element)

  try {
    $textPattern = $Element.GetCurrentPattern([System.Windows.Automation.TextPattern]::Pattern)
    if ($null -ne $textPattern) {
      $doc = $textPattern.DocumentRange
      if ($null -ne $doc) {
        $text = $doc.GetText(-1)
        if (-not [string]::IsNullOrWhiteSpace($text)) {
          return $text.Trim()
        }
      }
    }
  } catch {
  }

  try {
    $valuePattern = $Element.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern)
    if ($null -ne $valuePattern) {
      $text = $valuePattern.Current.Value
      if (-not [string]::IsNullOrWhiteSpace($text)) {
        return $text.Trim()
      }
    }
  } catch {
  }

  return $null
}

function Is-PlausibleMessageText {
  param([string]$Text)

  if ([string]::IsNullOrWhiteSpace($Text)) {
    return $false
  }

  $trimmed = $Text.Trim()
  if ($trimmed.Length -lt 2) {
    return $false
  }
  if ($trimmed -eq $WindowTitle) {
    return $false
  }

  $blocked = @(
    "Search", "Find", "Emoji", "Send", "Voice", "Video", "More", "Group Notice", "Chat Settings",
    "Pin", "Screenshot", "Message History", "File", "Image", "Member", "Input", "Recall", "Forward",
    "QQ", "Tencent QQ", "WeChat", "微信", "Message", "Online", "Offline"
  )

  foreach ($item in $blocked) {
    if ($trimmed -eq $item) {
      return $false
    }
  }

  return $true
}

function Infer-Speaker {
  param(
    [System.Windows.Automation.AutomationElement]$Element,
    [double]$WindowMid
  )

  try {
    $rect = $Element.Current.BoundingRectangle
    if ($rect.Left -ge $WindowMid - 40) {
      return "self"
    }
    if ($rect.Right -le $WindowMid + 40) {
      return "other"
    }
  } catch {
  }

  return "unknown"
}

function Is-InChatRegion {
  param(
    [System.Windows.Automation.AutomationElement]$Element,
    [object]$WindowRect
  )

  try {
    $rect = $Element.Current.BoundingRectangle
    $windowWidth = $WindowRect.Right - $WindowRect.Left
    $windowHeight = $WindowRect.Bottom - $WindowRect.Top
    if ($windowWidth -le 0 -or $windowHeight -le 0) {
      return $true
    }

    $centerX = (($rect.Left + $rect.Right) / 2) - $WindowRect.Left
    $centerY = (($rect.Top + $rect.Bottom) / 2) - $WindowRect.Top

    if ($windowWidth -gt 760 -and (
      $centerX -lt ($windowWidth * 0.24) -or
      $centerX -gt ($windowWidth * 0.88)
    )) {
      return $false
    }

    if ($windowHeight -gt 420 -and (
      $centerY -lt ($windowHeight * 0.10) -or
      $centerY -gt ($windowHeight * 0.86)
    )) {
      return $false
    }

    return $true
  } catch {
    return $true
  }
}

function Collect-TextNodes {
  param([System.Windows.Automation.AutomationElement]$WindowElement)

  $walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
  $queue = New-Object System.Collections.Generic.Queue[System.Windows.Automation.AutomationElement]
  $queue.Enqueue($WindowElement)
  $items = @()
  $windowRect = $WindowElement.Current.BoundingRectangle
  $windowMid = ($windowRect.Left + $windowRect.Right) / 2
  $visited = 0
  $maxNodes = 4000

  while ($queue.Count -gt 0) {
    $visited++
    if ($visited -gt $maxNodes) {
      break
    }

    $current = $queue.Dequeue()
    $name = $current.Current.Name
    $controlType = $current.Current.ControlType.ProgrammaticName
    $patternText = Get-PatternText -Element $current

    $candidateTexts = @()
    if (-not [string]::IsNullOrWhiteSpace($name)) {
      $candidateTexts += $name.Trim()
    }
    if (-not [string]::IsNullOrWhiteSpace($patternText) -and $patternText.Trim() -ne $name.Trim()) {
      $candidateTexts += $patternText.Trim()
    }

    $acceptControl =
      $controlType -like "*Text*" -or
      $controlType -like "*Edit*" -or
      $controlType -like "*Document*" -or
      $controlType -like "*ListItem*" -or
      $controlType -like "*Custom*" -or
      $controlType -like "*DataItem*"

    if ($acceptControl -and (Is-InChatRegion -Element $current -WindowRect $windowRect)) {
      foreach ($text in $candidateTexts) {
        if (Is-PlausibleMessageText -Text $text) {
          $speaker = Infer-Speaker -Element $current -WindowMid $windowMid
          $rect = $current.Current.BoundingRectangle
          $items += [PSCustomObject]@{
            speaker = $speaker
            text = ($text -replace "\s+", " ").Trim()
            confidence = if ($speaker -eq "unknown") { 0.5 } else { 0.75 }
            top = $rect.Top
            left = $rect.Left
            control_type = $controlType
          }
        }
      }
    }

    $child = $walker.GetFirstChild($current)
    while ($null -ne $child) {
      $queue.Enqueue($child)
      $child = $walker.GetNextSibling($child)
    }
  }

  return $items |
    Sort-Object top, left |
    Group-Object text, speaker |
    ForEach-Object { $_.Group[0] }
}

$windowElement = Get-WindowElement
if ($null -eq $windowElement) {
  throw "Could not find target window by title: $WindowTitle"
}

Activate-Window -WindowElement $windowElement
Invoke-HistoryScroll -Times 3
Start-Sleep -Milliseconds 200

$rawMessages = Collect-TextNodes -WindowElement $windowElement
$messages = $rawMessages | Select-Object speaker, text, confidence

if ($messages.Count -eq 0) {
  throw "No accessible text messages found. The target app may use custom-drawn controls or expose too little UI Automation text."
}

[PSCustomObject]@{
  window_title = $WindowTitle
  warnings = @(
    "Accessibility capture is best-effort and depends on the target app exposing text controls.",
    ("Collected {0} candidate items from UI Automation." -f $messages.Count)
  )
  messages = $messages
} | ConvertTo-Json -Depth 6
