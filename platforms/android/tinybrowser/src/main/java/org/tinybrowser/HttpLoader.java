package org.tinybrowser;

import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/** Loads {@code http:} and {@code https:} addresses with what Java brings along. */
public class HttpLoader implements Loader {
    private static final int MAX_THREADS = 6, TIMEOUT = 30_000;

    private final ExecutorService threads;

    public HttpLoader() {
        ThreadPoolExecutor t =
            new ThreadPoolExecutor(MAX_THREADS, MAX_THREADS, 10, TimeUnit.SECONDS, new LinkedBlockingQueue<>(), r -> {
                Thread thread = new Thread(r, "tinybrowser-http");
                thread.setDaemon(true);
                return thread;
            });
        t.allowCoreThreadTimeOut(true);
        threads = t;
    }

    @Override
    public boolean load(Request request, Reply reply) {
        String url = request.url.toLowerCase(Locale.ROOT);
        if (!url.startsWith("https:") && !url.startsWith("http:")) return false;
        threads.execute(() -> {
            try {
                run(request, reply);
            } catch (IOException | RuntimeException e) {
                reply.fail(e.toString());
            }
        });
        return true;
    }

    /** Can be overridden to add something to every request. */
    protected HttpURLConnection open(Request request) throws IOException {
        HttpURLConnection c = (HttpURLConnection) new URL(request.url).openConnection();
        c.setConnectTimeout(TIMEOUT);
        c.setReadTimeout(TIMEOUT);
        c.setRequestMethod(request.method);
        for (Map.Entry<String, Object> h : request.headers.entrySet()) {
            // Without this one, Java takes care of compression itself.
            if (!h.getKey().equalsIgnoreCase("accept-encoding")) {
                c.setRequestProperty(h.getKey(), String.valueOf(h.getValue()));
            }
        }
        return c;
    }

    private void run(Request request, Reply reply) throws IOException {
        HttpURLConnection c = open(request);
        try {
            if (request.body.length > 0) {
                c.setDoOutput(true);
                c.setFixedLengthStreamingMode(request.body.length);
                c.getOutputStream().write(request.body);
            }
            int status = c.getResponseCode();
            Map<String, String> headers = new LinkedHashMap<>();
            for (Map.Entry<String, List<String>> h : c.getHeaderFields().entrySet()) {
                String name = h.getKey();
                // Java has undone the encoding, so that the length is another one.
                boolean isWrong = name == null || name.equalsIgnoreCase("content-encoding")
                    || name.equalsIgnoreCase("content-length") || name.equalsIgnoreCase("transfer-encoding");
                if (!isWrong) headers.put(name, String.join(", ", h.getValue()));
            }
            reply.head(status, headers, c.getURL().toString());
            InputStream in = status >= 400 ? c.getErrorStream() : c.getInputStream();
            if (in != null) {
                byte[] buffer = new byte[1 << 16];
                for (int n; (n = in.read(buffer)) >= 0;) {
                    if (!reply.data(buffer, n)) break;
                }
                in.close();
            }
            reply.end();
        } finally {
            c.disconnect();
        }
    }
}
