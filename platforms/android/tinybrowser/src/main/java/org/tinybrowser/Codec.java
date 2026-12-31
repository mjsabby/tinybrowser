package org.tinybrowser;

import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * Values as bytes, for the way between Java and the engine. The other side is
 * {@code crates/jni/src/codec.rs}.
 */
final class Codec {
    private static final int MAX_DEPTH = 250;

    private byte[] data;
    private int at;

    private Codec(byte[] data) {
        this.data = data;
    }

    static byte[] write(Object value) {
        Codec c = new Codec(new byte[64]);
        c.put(value, 0);
        return Arrays.copyOf(c.data, c.at);
    }

    static Object read(byte[] data) {
        return new Codec(data).get();
    }

    private void need(int n) {
        if (n > data.length - at) {
            data = Arrays.copyOf(data, Math.max(Math.addExact(at, n), (int) Math.min(data.length * 2L, Integer.MAX_VALUE - 8)));
        }
    }

    private void putByte(int v) {
        need(1);
        data[at++] = (byte) v;
    }

    private void putInt(int v) {
        need(4);
        for (int i = 0; i < 4; i++) data[at++] = (byte) (v >> 8 * i);
    }

    private void putLong(long v) {
        need(8);
        for (int i = 0; i < 8; i++) data[at++] = (byte) (v >> 8 * i);
    }

    private void putBytes(byte[] b) {
        putInt(b.length);
        need(b.length);
        System.arraycopy(b, 0, data, at, b.length);
        at += b.length;
    }

    private void putText(String s) {
        putBytes(s.getBytes(StandardCharsets.UTF_8));
    }

    private void put(Object v, int depth) {
        if (depth > MAX_DEPTH) throw new IllegalArgumentException("The value is too deep");
        if (v == null) {
            putByte(0);
        } else if (v instanceof Boolean) {
            putByte((Boolean) v ? 2 : 1);
        } else if (v instanceof Number) {
            putByte(3);
            putLong(Double.doubleToRawLongBits(((Number) v).doubleValue()));
        } else if (v instanceof CharSequence || v instanceof Character) {
            putByte(4);
            putText(v.toString());
        } else if (v instanceof byte[]) {
            putByte(5);
            putBytes((byte[]) v);
        } else if (v instanceof double[]) {
            double[] a = (double[]) v;
            putByte(6);
            putInt(a.length);
            need(Math.multiplyExact(a.length, 8));
            for (double d : a) putLong(Double.doubleToRawLongBits(d));
        } else if (v instanceof float[]) {
            float[] a = (float[]) v;
            putByte(7);
            putInt(a.length);
            need(Math.multiplyExact(a.length, 4));
            for (float f : a) putInt(Float.floatToRawIntBits(f));
        } else if (v instanceof int[]) {
            int[] a = (int[]) v;
            putByte(8);
            putInt(a.length);
            need(Math.multiplyExact(a.length, 4));
            for (int i : a) putInt(i);
        } else if (v instanceof Object[]) {
            put(Arrays.asList((Object[]) v), depth);
        } else if (v instanceof Map) {
            Map<?, ?> m = (Map<?, ?>) v;
            putByte(10);
            putInt(m.size());
            for (Map.Entry<?, ?> e : m.entrySet()) {
                putText(String.valueOf(e.getKey()));
                put(e.getValue(), depth + 1);
            }
        } else if (v instanceof Iterable) {
            putByte(9);
            int start = at, n = 0;
            putInt(0);
            for (Object o : (Iterable<?>) v) {
                put(o, depth + 1);
                n++;
            }
            int end = at;
            at = start;
            putInt(n);
            at = end;
        } else {
            throw new IllegalArgumentException("Scripts cannot use a " + v.getClass().getName());
        }
    }

    private int getInt() {
        int v = 0;
        for (int i = 0; i < 4; i++) v |= (data[at++] & 0xff) << 8 * i;
        return v;
    }

    private long getLong() {
        return (getInt() & 0xffffffffL) | (long) getInt() << 32;
    }

    private String getText() {
        int n = getInt();
        String s = new String(data, at, n, StandardCharsets.UTF_8);
        at += n;
        return s;
    }

    private Object get() {
        int kind = data[at++];
        switch (kind) {
            case 0:
                return null;
            case 1:
            case 2:
                return kind == 2;
            case 3:
                return Double.longBitsToDouble(getLong());
            case 4:
                return getText();
            case 5: {
                int n = getInt();
                at += n;
                return Arrays.copyOfRange(data, at - n, at);
            }
            case 6: {
                double[] a = new double[getInt()];
                for (int i = 0; i < a.length; i++) a[i] = Double.longBitsToDouble(getLong());
                return a;
            }
            case 7: {
                float[] a = new float[getInt()];
                for (int i = 0; i < a.length; i++) a[i] = Float.intBitsToFloat(getInt());
                return a;
            }
            case 8: {
                int[] a = new int[getInt()];
                for (int i = 0; i < a.length; i++) a[i] = getInt();
                return a;
            }
            case 9: {
                int n = getInt();
                List<Object> l = new ArrayList<>(n);
                for (int i = 0; i < n; i++) l.add(get());
                return l;
            }
            case 10: {
                int n = getInt();
                Map<String, Object> m = new LinkedHashMap<>(n * 2);
                for (int i = 0; i < n; i++) {
                    String name = getText();
                    m.put(name, get());
                }
                return m;
            }
            default:
                throw new IllegalStateException("Unknown kind of value: " + kind);
        }
    }
}
