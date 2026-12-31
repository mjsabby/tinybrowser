import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.atomic.AtomicInteger;
import org.tinybrowser.Answer;
import org.tinybrowser.Engine;
import org.tinybrowser.ScriptException;

/** Uses the engine as a program in Java does. */
public class EngineTest {
    static int failures = 0;

    static void check(Object expected, Object found) {
        boolean ok = Arrays.deepEquals(new Object[] {expected}, new Object[] {found});
        if (!ok) {
            failures++;
            System.out.println("expected " + show(expected) + ", found " + show(found) + " at "
                + Thread.currentThread().getStackTrace()[2]);
        }
    }

    static String show(Object o) {
        return Arrays.deepToString(new Object[] {o});
    }

    static String failure(Engine e, String script) {
        try {
            return "returned " + e.eval(script);
        } catch (ScriptException x) {
            return x.getMessage();
        }
    }

    static int rgb(ByteBuffer b, int stride, int x, int y) {
        int at = (y * stride + x) * 4;
        return (b.get(at) & 0xff) << 16 | (b.get(at + 1) & 0xff) << 8 | b.get(at + 2) & 0xff;
    }

    public static void main(String[] args) throws Exception {
        AtomicInteger wakes = new AtomicInteger();
        Engine.Config config = new Engine.Config().size(64, 48, 2).scrollbars(false).language("de-DE")
            .wake(wakes::incrementAndGet).background(0xff00ff00).loader((request, reply) -> {
                if (request.url.equals("https://example.org/data")) {
                    check("POST", request.method);
                    check("a=b", new String(request.body, StandardCharsets.UTF_8));
                    check("1", request.headers.get("x-own"));
                    new Thread(() -> {
                        Map<String, String> h = new LinkedHashMap<>();
                        h.put("Content-Type", "text/plain");
                        h.put("X-Test", "yes");
                        reply.head(201, h, "https://example.org/moved");
                        reply.data("from ".getBytes(), 5);
                        reply.content("ignored", "Java".getBytes());
                    }).start();
                    return true;
                }
                if (request.url.endsWith("throw")) throw new IllegalStateException("for the test");
                return false;
            });
        Engine e = new Engine(config);
        e.bind("sum", a -> {
            double s = 0;
            for (double v : (double[]) a[0]) s += v;
            return s;
        });
        e.bind("busy", a -> {
            e.run();
            return null;
        });
        e.bind("same", a -> a);
        e.bindAsync("query", (a, answer) -> {
            if (a.length == 0) throw new Exception("What?");
            new Thread(() -> give(answer)).start();
        });
        e.loadHtml("<!DOCTYPE html><html lang=en><head><title>Tést 😀</title><style>html{background:#102030}"
            + "#b{position:absolute;left:8px;top:4px;width:16px;height:8px;background:#f80}</style></head><body>"
            + "<div id=b></div><input id=i style='position:absolute;top:14px;left:0;width:30px'><script>"
            + "b.onclick = () => host.postMessage({ n: new Uint8Array([1, 2]), t: 'x' });"
            + "let got; host.addEventListener('message', (e) => got = e.data);</script></body></html>",
            "https://example.org/a");
        check(true, e.settle(5000));
        check("Tést 😀", e.title());
        check("https://example.org/a", e.url());
        check("de-DE", e.eval("navigator.language"));

        ByteBuffer pixels = ByteBuffer.allocateDirect(70 * 48 * 4);
        e.invalidate();
        check(new int[] {0, 0, 64, 48}, e.frame());
        e.paint(pixels, 70, 0, 0, 64, 48);
        check(0x102030, rgb(pixels, 70, 0, 0));
        check(0xff8800, rgb(pixels, 70, 20, 10));
        check(0, rgb(pixels, 70, 64, 0));
        try {
            e.paint(pixels, 80, 0, 0, 64, 48);
            check("an exception", null);
        } catch (IllegalArgumentException x) {
            // The buffer is too small for this.
        }
        e.eval("b.style.background = '#fff'");
        check(Engine.FRAME, e.run());
        check(new int[] {16, 8, 48, 24}, e.frame());

        e.pointer(Engine.DOWN, Engine.MOUSE, 10, 6, 0, 0, 0, 0);
        e.pointer(Engine.UP, Engine.MOUSE, 10, 6, 0, 0, 0, 0);
        e.pointer(Engine.DOWN, Engine.MOUSE, 10, 20, 0, 0, 0, 0);
        e.pointer(Engine.UP, Engine.MOUSE, 10, 20, 0, 0, 0, 0);
        e.key("a", "KeyA", true, false, 0);
        e.text("a");
        e.compose("ä");
        e.text("ö");
        check("aö", e.eval("i.value"));
        e.run();
        e.frame();
        Object message = null, input = null;
        for (Engine.Event v : e.events()) {
            if (v.name.equals("message")) message = v.value;
            if (v.name.equals("textinput")) input = v.value;
        }
        check(true, message instanceof Map && Arrays.equals((byte[]) ((Map<?, ?>) message).get("n"), new byte[] {1, 2}));
        check(true, input instanceof Map && "text".equals(((Map<?, ?>) input).get("type")));

        check(6.5, e.eval("host.sum(new Float64Array([1, 2, 3.5]))"));
        check(true, failure(e, "host.sum(1)").contains("ClassCastException")
            || failure(e, "host.sum(1)").contains("cannot be cast"));
        check(true, failure(e, "host.busy()").contains("busy"));
        check(true, failure(e, "null.x").startsWith("TypeError"));
        check(Arrays.asList(1.0, "ä\0😀", null, true, Arrays.asList()), e.eval("host.same(1, 'ä\\0😀', null, true, [])"));
        check(new float[] {0.5f}, ((List<?>) e.eval("host.same(new Float32Array([0.5]))")).get(0));
        check(new int[] {-7}, ((List<?>) e.eval("host.same(new Int32Array([-7]))")).get(0));
        wakes.set(0);
        e.eval("var out = []; host.query(1).then((r) => out.push(r.list[1], r.map.a[1]));"
            + "host.query().catch((e) => out.push(e.message));"
            + "fetch('/data', { method: 'POST', body: 'a=b', headers: { 'X-Own': 1 } })"
            + ".then(async (r) => out.push(r.url, r.status + r.headers.get('x-test') + await r.text()));"
            + "fetch('/throw').catch((e) => out.push(e.name));");
        check(true, e.settle(5000));
        check(true, wakes.get() > 0);
        check("201yesfrom Java,TypeError,What?,https://example.org/moved,true,two", e.eval("out.sort().join()"));
        e.postMessage(Arrays.asList(1, 2.5, "three"));
        check("[1,2.5,\"three\"]", e.eval("JSON.stringify(got)"));

        // Much data, many times: nothing piles up.
        double[] column = new double[100_000];
        Arrays.fill(column, 0.25);
        e.bind("column", a -> column);
        check(25_000.0 * 200, e.eval("let s = 0; for (let i = 0; i < 200; i++) s += host.sum(host.column()); s"));

        new Thread(() -> {
            try {
                Thread.sleep(100);
            } catch (InterruptedException x) {
                return;
            }
            e.interrupt();
        }).start();
        check(true, failure(e, "for (;;);").contains("interrupted"));
        check(3.0, e.eval("1 + 2"));
        check(7.0, e.eval("new Promise((r) => setTimeout(r, 5, 7))", 1000));

        boolean[] refused = {false};
        Thread other = new Thread(() -> {
            try {
                e.title();
            } catch (IllegalStateException x) {
                refused[0] = true;
            }
        });
        other.start();
        other.join();
        check(true, refused[0]);

        e.close();
        e.close();
        e.interrupt();
        try {
            e.title();
            check("an exception", null);
        } catch (IllegalStateException x) {
            // It is closed.
        }
        for (int i = 0; i < 20; i++) {
            try (Engine again = new Engine(new Engine.Config().size(100, 100, 1))) {
                again.loadHtml("<!DOCTYPE html><html lang=en><head><title>" + i + "</title></head><body>a</body></html>", "about:blank");
                check(true, again.settle(1000));
                check("" + i, again.title());
            }
        }
        System.out.println(failures == 0 ? "all is well" : failures + " failures");
        System.exit(failures == 0 ? 0 : 1);
    }

    static void give(Answer answer) {
        Map<String, Object> m = new LinkedHashMap<>(), inner = new LinkedHashMap<>();
        inner.put("a", new Object[] {1, true});
        m.put("list", Arrays.asList("one", "two"));
        m.put("map", inner);
        answer.give(m);
        answer.give(null);
    }
}
