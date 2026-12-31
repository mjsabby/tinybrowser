# The engine calls these by name.
-keep class org.tinybrowser.Engine {
    native <methods>;
    private void onWake();
    private boolean onLoad(byte[], long);
    private byte[] onCall(int, byte[], long);
}
