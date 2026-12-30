package com.moulberry.pandora;

import java.awt.image.BufferedImage;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.net.URL;
import java.net.URLConnection;
import javax.imageio.ImageIO;

/** Run in a fresh JVM. No network connection or Minecraft account is needed. */
public class LegacyUrlsTest {
    private static void check(boolean condition, String message) {
        if (!condition) {
            throw new AssertionError(message);
        }
    }

    public static void main(String[] args) throws Exception {
        LegacyUrls urls = new LegacyUrls();
        urls.enable("login");
        urls.install("net.minecraft.client.Minecraft");
        String skin = "http://s3.amazonaws.com/MinecraftSkins/Player.png";
        check(!(new URL(skin).openConnection() instanceof LegacySkins.Connection), "skins must be opt-in");
        for (String host : new String[] {"www.minecraft.net", "session.minecraft.net"}) {
            String path = "/game/joinserver.jsp?user=Player&serverId=test";
            URLConnection connection = new URL("http://" + host + path).openConnection();
            check(connection.getURL().toString().equals("https://session.minecraft.net" + path), "legacy login");
        }
        BufferedImage local = new BufferedImage(64, 64, BufferedImage.TYPE_INT_ARGB);
        local.setRGB(8, 8, 0xff123456);
        ByteArrayOutputStream stored = new ByteArrayOutputStream();
        ImageIO.write(local, "png", stored);
        urls.offlineSkin("player", stored.toByteArray(), false);
        BufferedImage found = ImageIO.read(new URL(skin).openStream());
        check(found.getHeight() == 32 && found.getRGB(8, 8) == 0xff123456, "local skin without remote lookup");
        check(!(new URL(skin.replace("Player", "Other")).openConnection() instanceof LegacySkins.Connection),
            "other players must still be opt-in");
        urls.enable("skins");
        check(((java.net.HttpURLConnection) new URL("http://skins.minecraft.net/MinecraftCloaks/Player.png")
            .openConnection()).getResponseCode() == 404, "no namesake cape");
        for (String url : new String[] {skin, "http://www.minecraft.net/skin/Player.png",
                "http://skins.minecraft.net/MinecraftSkins/Player.png"}) {
            check(new URL(url).openConnection() instanceof LegacySkins.Connection, url);
            check(!LegacySkins.requested(new URL(url)).cape, url);
        }
        for (String url : new String[] {"http://www.minecraft.net/cloak/get.jsp?user=Player",
                "http://s3.amazonaws.com/MinecraftCloaks/Player.png"}) {
            LegacySkins.Texture texture = LegacySkins.requested(new URL(url));
            check(texture.cape && texture.player.equals("Player"), url);
        }
        String ordinary = "http://example.org/game/joinserver.jsp";
        check(new URL(ordinary).openConnection().getURL().toString().equals(ordinary), "unrelated HTTP request");
        BufferedImage modern = new BufferedImage(64, 64, BufferedImage.TYPE_INT_ARGB);
        modern.setRGB(20, 21, 0xff0000ff);
        modern.setRGB(20, 37, 0xffff0000);
        modern.setRGB(20, 53, 0xff00ff00); // The left leg has no separate texture in Beta.
        modern.setRGB(46, 20, 0xffabcdef);
        ByteArrayOutputStream data = new ByteArrayOutputStream();
        ImageIO.write(modern, "png", data);
        BufferedImage old = ImageIO.read(new ByteArrayInputStream(LegacySkins.toOldLayout(data.toByteArray(), true)));
        check(old.getWidth() == 64 && old.getHeight() == 32, "legacy layout");
        check(old.getRGB(20, 21) == 0xffff0000, "jacket overlay");
        check(old.getRGB(47, 20) == 0xffabcdef, "slim arm");
    }
}
