package com.moulberry.pandora;

import java.awt.image.BufferedImage;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.Proxy;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.Base64;
import java.util.Locale;
import java.util.concurrent.ConcurrentHashMap;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import javax.imageio.ImageIO;

/**
 * Finds the skin and cape of a player by name, the way games up to 1.7.5 ask for them, and turns
 * skins made for newer versions into ones those games can show.
 */
class LegacySkins {
    private static final String UUID_URL = "https://api.mojang.com/users/profiles/minecraft/";
    private static final String PROFILE_URL = "https://sessionserver.mojang.com/session/minecraft/profile/";
    private static final String TEXTURE_HOST = "textures.minecraft.net";
    private static final int TIMEOUT_MS = 15_000;
    // Someone who changes their skin shows it when they next come into view after this
    private static final long PLAYER_LIFETIME_NS = 5L * 60 * 1_000_000_000;

    private static final Pattern NAME = Pattern.compile("\\w{1,25}");
    private static final Pattern PROFILE_ID = Pattern.compile("\"id\"\\s*:\\s*\"([0-9a-fA-F]{32})\"");
    private static final Pattern PROPERTY_VALUE = Pattern.compile("\"value\"\\s*:\\s*\"([A-Za-z0-9+/=]+)\"");
    private static final Pattern TEXTURE_URL = Pattern.compile("\"url\"\\s*:\\s*\"https?://([^/\"]+)(/[^\"]+)\"");
    private static final Pattern SLIM = Pattern.compile("\"model\"\\s*:\\s*\"slim\"");

    private static final ConcurrentHashMap<String, Player> PLAYERS = new ConcurrentHashMap<>();

    static class Texture {
        final String player;
        final boolean cape;

        Texture(String player, boolean cape) {
            this.player = player;
            this.cape = cape;
        }
    }

    /** The skin or cape a game means by this address, or null if it isn't one of those. */
    static Texture requested(URL url) {
        String host = url.getHost().toLowerCase(Locale.ROOT);
        String file = url.getFile();
        // Beta 1.5 to 1.2.5, then 1.3 to 1.7.5
        if (host.equals("s3.amazonaws.com") || host.equals("skins.minecraft.net")) {
            Texture texture = between(file, "/MinecraftSkins/", ".png", false);
            return texture != null ? texture : between(file, "/MinecraftCloaks/", ".png", true);
        }
        // Everything older
        if (host.equals("www.minecraft.net") || host.equals("minecraft.net")) {
            Texture texture = between(file, "/skin/", ".png", false);
            return texture != null ? texture : between(file, "/cloak/get.jsp?user=", "", true);
        }
        return null;
    }

    private static Texture between(String file, String prefix, String suffix, boolean cape) {
        if (!file.startsWith(prefix) || !file.endsWith(suffix) || file.length() < prefix.length() + suffix.length()) {
            return null;
        }
        return new Texture(file.substring(prefix.length(), file.length() - suffix.length()), cape);
    }

    /** The textures a player has. Locked while they are looked up, as the game asks for both at once. */
    private static class Player {
        private boolean known;
        private long since;
        private URL skin;
        private boolean slim;
        private URL cape;

        private void update(String name, Proxy proxy) throws IOException {
            if (this.known && System.nanoTime() - this.since < PLAYER_LIFETIME_NS) {
                return;
            }

            this.skin = null;
            this.slim = false;
            this.cape = null;
            String id = find(PROFILE_ID, download(new URL(UUID_URL + name), proxy));
            String property = id == null ? null : find(PROPERTY_VALUE, download(new URL(PROFILE_URL + id), proxy));
            if (property != null) {
                String textures = new String(Base64.getDecoder().decode(property), StandardCharsets.UTF_8);
                String skin = object(textures, "SKIN");
                String cape = object(textures, "CAPE");
                this.skin = textureUrl(skin);
                this.slim = SLIM.matcher(skin).find();
                this.cape = textureUrl(cape);
            }
            this.known = true;
            this.since = System.nanoTime();
        }
    }

    /** The texture as a PNG, or null if the player doesn't exist or doesn't have one. */
    private static byte[] fetch(Texture texture, Proxy proxy) throws IOException {
        if (!NAME.matcher(texture.player).matches()) {
            return null;
        }
        Player player = PLAYERS.computeIfAbsent(texture.player.toLowerCase(Locale.ROOT), name -> new Player());
        URL url;
        boolean slim;
        synchronized (player) {
            player.update(texture.player, proxy);
            url = texture.cape ? player.cape : player.skin;
            slim = player.slim;
        }

        byte[] png = url == null ? null : download(url, proxy);
        return png == null || texture.cape ? png : toOldLayout(png, slim);
    }

    private static byte[] download(URL url, Proxy proxy) throws IOException {
        HttpURLConnection connection = (HttpURLConnection) LegacyUrls.open(url, proxy);
        connection.setConnectTimeout(TIMEOUT_MS);
        connection.setReadTimeout(TIMEOUT_MS);
        try {
            int status = connection.getResponseCode();
            if (status == HttpURLConnection.HTTP_NOT_FOUND || status == HttpURLConnection.HTTP_NO_CONTENT) {
                return null;
            }
            if (status != HttpURLConnection.HTTP_OK) {
                throw new IOException(url.getHost() + " answered with status " + status);
            }
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] buffer = new byte[8192];
            try (InputStream in = connection.getInputStream()) {
                int count;
                while ((count = in.read(buffer)) != -1) {
                    bytes.write(buffer, 0, count);
                }
            }
            return bytes.toByteArray();
        } finally {
            connection.disconnect();
        }
    }

    private static String find(Pattern pattern, byte[] json) {
        if (json == null) {
            return null;
        }
        Matcher matcher = pattern.matcher(new String(json, StandardCharsets.UTF_8));
        return matcher.find() ? matcher.group(1) : null;
    }

    /** What is inside the braces after a key, or nothing if the key isn't there. */
    private static String object(String json, String key) {
        int start = json.indexOf("\"" + key + "\"");
        start = start == -1 ? -1 : json.indexOf('{', start);
        if (start == -1) {
            return "";
        }
        int depth = 0;
        for (int i = start; i < json.length(); i++) {
            char c = json.charAt(i);
            if (c == '{') {
                depth++;
            } else if (c == '}' && --depth == 0) {
                return json.substring(start + 1, i);
            }
        }
        return "";
    }

    private static URL textureUrl(String texture) throws IOException {
        Matcher matcher = TEXTURE_URL.matcher(texture);
        if (!matcher.find() || !matcher.group(1).equalsIgnoreCase(TEXTURE_HOST)) {
            return null;
        }
        return new URL("https://" + TEXTURE_HOST + matcher.group(2));
    }

    /**
     * Since 1.8 skins are twice as tall, with a second layer for more than the head, a left arm and
     * leg of their own, and optionally arms that are 3 pixels wide. Older games only know the top
     * half, so the second layer is drawn onto it and thin arms are made as wide as usual.
     */
    static byte[] toOldLayout(byte[] png, boolean slim) throws IOException {
        BufferedImage skin = ImageIO.read(new ByteArrayInputStream(png));
        if (skin == null || skin.getWidth() != 64 || skin.getHeight() != 64) {
            return png;
        }

        BufferedImage old = new BufferedImage(64, 32, BufferedImage.TYPE_INT_ARGB);
        for (int y = 0; y < 32; y++) {
            for (int x = 0; x < 64; x++) {
                int color = skin.getRGB(x, y);
                if (y >= 16 && x < 56) {
                    color = over(skin.getRGB(x, y + 16), color);
                }
                old.setRGB(x, y, color);
            }
        }

        if (slim) {
            // Right to left, as each side moves over the one after it
            widen(old, 51, 52, 20, 12);
            copy(old, 47, 48, 20, 12);
            widen(old, 44, 44, 20, 12);
            widen(old, 47, 48, 16, 4);
            widen(old, 44, 44, 16, 4);
        }

        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        ImageIO.write(old, "png", bytes);
        return bytes.toByteArray();
    }

    /** Stretches 3 columns to 4 by repeating the middle one, which keeps shaded edges in place. */
    private static void widen(BufferedImage image, int from, int to, int y, int height) {
        int[] columns = image.getRGB(from, y, 3, height, null, 0, 3);
        for (int row = 0; row < height; row++) {
            for (int x = 0; x < 4; x++) {
                image.setRGB(to + x, y + row, columns[row * 3 + (x < 2 ? x : x - 1)]);
            }
        }
    }

    private static void copy(BufferedImage image, int from, int to, int y, int height) {
        image.setRGB(to, y, 4, height, image.getRGB(from, y, 4, height, null, 0, 4), 0, 4);
    }

    private static int over(int top, int bottom) {
        int alpha = top >>> 24;
        if (alpha == 255 || (bottom >>> 24) == 0) {
            return top;
        }
        int color = bottom & 0xFF000000;
        for (int shift = 0; shift < 24; shift += 8) {
            int mixed = ((top >> shift & 0xFF) * alpha + (bottom >> shift & 0xFF) * (255 - alpha) + 127) / 255;
            color |= mixed << shift;
        }
        return color;
    }

    static class Connection extends HttpURLConnection {
        private final Texture texture;
        private final Proxy proxy;
        private final byte[] local;
        private byte[] png;

        Connection(URL url, Texture texture, Proxy proxy, byte[] local) {
            super(url);
            this.texture = texture;
            this.proxy = proxy;
            this.local = local;
        }

        @Override
        public void connect() throws IOException {
            if (this.connected) {
                return;
            }
            this.png = this.local == null ? fetch(this.texture, this.proxy) : (this.texture.cape ? null : this.local);
            this.responseCode = this.png == null ? HTTP_NOT_FOUND : HTTP_OK;
            this.responseMessage = this.png == null ? "Not Found" : "OK";
            this.connected = true;
        }

        @Override
        public int getResponseCode() throws IOException {
            this.connect();
            return this.responseCode;
        }

        @Override
        public String getResponseMessage() throws IOException {
            this.connect();
            return this.responseMessage;
        }

        @Override
        public InputStream getInputStream() throws IOException {
            this.connect();
            if (this.png == null) {
                throw new FileNotFoundException(this.url.toString());
            }
            return new ByteArrayInputStream(this.png);
        }

        @Override
        public String getHeaderField(String name) {
            try {
                this.connect();
            } catch (IOException e) {
                return null;
            }
            if (this.png == null) {
                return null;
            }
            if ("content-length".equalsIgnoreCase(name)) {
                return Integer.toString(this.png.length);
            }
            return "content-type".equalsIgnoreCase(name) ? "image/png" : null;
        }

        @Override
        public void disconnect() {
        }

        @Override
        public boolean usingProxy() {
            return this.proxy != null && this.proxy.type() != Proxy.Type.DIRECT;
        }
    }
}
