package com.moulberry.pandora;

import java.io.IOException;
import java.net.MalformedURLException;
import java.net.Proxy;
import java.net.URL;
import java.net.URLConnection;
import java.net.URLStreamHandler;
import java.net.URLStreamHandlerFactory;

/**
 * Answers addresses old versions of the game still use but which nothing sits behind anymore. The
 * game itself isn't changed, and every other address is left to Java's own handler.
 */
class LegacyUrls extends URLStreamHandler implements URLStreamHandlerFactory {
    private static final String OLD_HOST = "www.minecraft.net";
    private static final String JOIN_PATH = "/game/joinserver.jsp";
    // The request has the access token in it, so it goes over https
    private static final String JOIN_HOST = "https://session.minecraft.net";

    // Made before this class handles http, so URLs based on it keep using Java's own handler
    private final URL http;

    /**
     * Lets games up to Beta 1.7.3 log in to servers. They tell www.minecraft.net which server they
     * are joining, which now only redirects to https, and Java doesn't follow that from http. The
     * address Beta 1.8 moved to takes the same request and still answers.
     */
    private boolean login;
    /** Finds the skins and capes of games up to 1.7.5, which ask for them by player name. */
    private boolean skins;
    private String offlinePlayer;
    private byte[] offlineTexture;

    void offlineSkin(String player, byte[] png, boolean slim) throws IOException {
        this.offlineTexture = LegacySkins.toOldLayout(png, slim);
        this.offlinePlayer = player;
    }

    LegacyUrls() throws MalformedURLException {
        this.http = new URL("http://" + OLD_HOST);
    }

    void enable(String feature) {
        if (feature.equals("login")) {
            this.login = true;
        } else if (feature.equals("skins")) {
            this.skins = true;
        }
    }

    void install(String mainClass) throws ReflectiveOperationException {
        if (!this.login && !this.skins && this.offlinePlayer == null) {
            return;
        }
        // Quilt owns the JVM's single URL factory to load its virtual file systems.
        // Register with that factory so both Quilt and the old HTTP endpoints work.
        if (mainClass.startsWith("org.quiltmc.")) {
            Class.forName("org.quiltmc.loader.impl.filesystem.DelegatingUrlStreamHandlerFactory")
                .getMethod("appendFactory", URLStreamHandlerFactory.class).invoke(null, this);
        } else {
            URL.setURLStreamHandlerFactory(this);
        }
    }

    @Override
    public URLStreamHandler createURLStreamHandler(String protocol) {
        return protocol.equals("http") ? this : null;
    }

    @Override
    protected URLConnection openConnection(URL url) throws IOException {
        return this.openConnection(url, null);
    }

    @Override
    protected URLConnection openConnection(URL url, Proxy proxy) throws IOException {
        if (this.skins || this.offlinePlayer != null) {
            LegacySkins.Texture texture = LegacySkins.requested(url);
            if (texture != null) {
                if (texture.player.equalsIgnoreCase(this.offlinePlayer)) {
                    // Never get the cape of an online namesake.
                    return new LegacySkins.Connection(url, texture, proxy, this.offlineTexture);
                }
                if (this.skins) {
                    return new LegacySkins.Connection(url, texture, proxy, null);
                }
            }
        }

        URL target;
        if (this.login && JOIN_PATH.equals(url.getPath())
            && (OLD_HOST.equalsIgnoreCase(url.getHost()) || "session.minecraft.net".equalsIgnoreCase(url.getHost()))) {
            target = new URL(JOIN_HOST + url.getFile());
        } else {
            target = new URL(this.http, url.toExternalForm());
        }
        return open(target, proxy);
    }

    static URLConnection open(URL url, Proxy proxy) throws IOException {
        return proxy == null ? url.openConnection() : url.openConnection(proxy);
    }

    @Override
    protected int getDefaultPort() {
        return 80;
    }
}
