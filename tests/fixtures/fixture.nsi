Name "PusaFixture"
OutFile "nsis-fixture.exe"
InstallDir "$TEMP\PusaFixture"
ShowInstDetails nevershow
Section "Main"
  SetOutPath "$INSTDIR"
  File "sample.tap"
SectionEnd
