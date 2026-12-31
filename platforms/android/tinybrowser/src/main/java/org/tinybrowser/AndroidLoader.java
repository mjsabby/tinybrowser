package org.tinybrowser;

import android.content.Context;
import android.net.Uri;
import android.webkit.MimeTypeMap;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;

/** Loads assets of the application ({@code file:///android_asset/…}) and from the network. */
public class AndroidLoader extends HttpLoader {
    private static final String ASSETS = "/android_asset/";

    private final Context context;
    private final Loader first;

    /** Asks another loader first, if there is one. */
    public AndroidLoader(Context context, Loader first) {
        this.context = context;
        this.first = first;
    }

    @Override
    public boolean load(Request request, Reply reply) {
        if (first != null && first.load(request, reply)) return true;
        Uri uri = Uri.parse(request.url);
        String path = uri.getPath();
        if (!"file".equals(uri.getScheme()) || path == null || !path.startsWith(ASSETS)) {
            return super.load(request, reply);
        }
        String name = path.substring(ASSETS.length());
        try (InputStream in = context.getAssets().open(name)) {
            ByteArrayOutputStream out = new ByteArrayOutputStream(Math.max(32, in.available()));
            byte[] buffer = new byte[1 << 16];
            for (int n; (n = in.read(buffer)) >= 0;) out.write(buffer, 0, n);
            reply.content(type(name), out.toByteArray());
        } catch (IOException e) {
            reply.fail("There is no asset " + name);
        }
        return true;
    }

    private static String type(String name) {
        String extension = name.substring(name.lastIndexOf('.') + 1).toLowerCase(java.util.Locale.ROOT);
        switch (extension) {
            case "html":
                return "text/html; charset=utf-8";
            case "js":
            case "mjs":
                return "text/javascript";
            case "css":
                return "text/css";
            case "json":
                return "application/json";
            case "svg":
                return "image/svg+xml";
            default: {
                String type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension);
                return type == null ? "application/octet-stream" : type;
            }
        }
    }
}
