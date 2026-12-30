# Write a short spoken test clip (16 kHz mono 16-bit WAV) with the Windows voice.
param([Parameter(Mandatory)][string]$Out, [Parameter(Mandatory)][string]$Text)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Speech
$format = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
$voice = New-Object System.Speech.Synthesis.SpeechSynthesizer
$voice.SetOutputToWaveFile($Out, $format)
$voice.Speak($Text)
$voice.Dispose()
