-keep class com.rokartur.rscode.NativeBridge { *; }
-keep class com.rokartur.rscode.MainActivity {
    public void showSoftKeyboard();
    public void hideSoftKeyboard();
    public java.lang.String readClipboardText();
    public void writeClipboardText(java.lang.String);
    public void openUrl(java.lang.String);
    public void requestFrame();
    public void finishApp();
    public void onNativeStatus(java.lang.String, boolean);
    public void onFirstFrameDrawn();
    public byte[] httpRequest(java.lang.String, java.lang.String, java.lang.String[], byte[], int);
    public boolean isTermuxAvailable();
    public java.lang.String launchTermuxCommand(java.lang.String, java.lang.String[], java.lang.String);
    public void openDebugOverlay();
    public void openSystemFilePicker(long, int, boolean, java.lang.String);
}
