package org.tinybrowser;

import java.util.Collections;
import java.util.Map;

/** What a page wants to have. */
public final class Request {
    public final String method;
    public final String url;
    public final Map<String, Object> headers;
    public final byte[] body;

    Request(String method, String url, Map<String, Object> headers, byte[] body) {
        this.method = method;
        this.url = url;
        this.headers = Collections.unmodifiableMap(headers);
        this.body = body;
    }
}
