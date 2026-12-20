# Xdownload2 브라우저 연결

1. `xdownload2.exe`를 계속 사용할 위치에 놓고 `xdownload2-browser.zip`을 폴더에 풉니다.
2. PowerShell에서 압축을 푼 폴더로 이동한 뒤 아래 명령을 실행합니다. 경로는 실제 exe 위치에 맞춥니다.

   ```powershell
   .\connect.ps1 -Exe 'C:\Apps\Xdownload2\xdownload2.exe'
   ```

3. Chrome의 `chrome://extensions` 또는 Edge의 `edge://extensions`에서 개발자 모드를 켜고 **압축해제된 확장 프로그램을 로드**에서 `extension` 폴더를 선택합니다.
4. 페이지나 링크를 우클릭해 **Xdownload2**를 선택합니다. 열린 앱 창에서 형식과 폴더를 확인하고 다운로드합니다.

툴바의 Xdownload2 버튼에서는 현재 웹페이지의 영상·음원과 이미 로드한 HLS·DASH 주소를 선택할 수 있습니다. 일시적인 blob 주소나 다른 출처의 프레임 안에만 있는 미디어는 목록에 표시되지 않을 수 있습니다.

선택한 링크와 모드만 Windows 네이티브 메시지로 전달합니다. 별도 서버가 필요하지 않습니다. exe를 옮겼을 때는 2단계를 다시 실행합니다. 연결 실패 시 확장의 `!` 배지에 마우스를 올리면 오류가 표시됩니다.

제거하려면 브라우저 확장을 삭제하고 압축을 푼 폴더에서 `.\connect.ps1 -Remove`를 실행합니다. 연결 정보는 현재 Windows 사용자에게만 적용됩니다.
