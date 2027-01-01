package qzi.ingame;

import java.net.HttpURLConnection;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.HashSet;
import java.util.HexFormat;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;

/** Who plays through QZI Launcher. The whole list is fetched and compared here, so nobody learns whom you play with. */
final class Online {
    private static final int LENGTH = 16;
    private static final long PAUSE = 90_000, OLD = 300_000;
    private static volatile Set<String> all = Set.of();
    private static final Map<UUID, String> HASHES = new ConcurrentHashMap<>();

    static boolean nobody() {
        return all.isEmpty();
    }

    static boolean has(UUID id) {
        if (id == null) return false;
        if (HASHES.size() > 20_000) HASHES.clear();
        return all.contains(HASHES.computeIfAbsent(id, Online::hash));
    }

    static String hash(UUID id) {
        try {
            byte[] h = MessageDigest.getInstance("SHA-256").digest(id.toString().getBytes(StandardCharsets.UTF_8));
            return HexFormat.of().formatHex(h, 0, LENGTH / 2);
        } catch (java.security.NoSuchAlgorithmException e) {
            return "";
        }
    }

    static void start(String server, String id, String key) {
        if (server == null || server.isEmpty() || id == null || key == null) return;
        Thread t = new Thread(() -> {
            String me = hash(UUID.fromString(id));
            long good = 0;
            boolean first = true;
            // Minecraft's classes may only be used once the game has set itself up, and its start needs the processor more.
            while (!Badge.canLook()) pause(500);
            pause(Long.getLong("qzi.wait", 15_000));
            while (true) {
                try {
                    Set<String> now = ask(server, me + " " + key);
                    if (first) Badge.prepare(now.size());
                    first = false;
                    all = now;
                    good = System.nanoTime();
                } catch (Throwable e) {
                    if (System.nanoTime() - good > OLD * 1_000_000) all = Set.of();
                }
                pause(PAUSE);
            }
        }, "QZI online");
        t.setDaemon(true);
        t.setPriority(Thread.MIN_PRIORITY);
        t.start();
    }

    private static void pause(long ms) {
        try {
            Thread.sleep(ms);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    private static Set<String> ask(String server, String body) throws Exception {
        HttpURLConnection c = (HttpURLConnection) URI.create(server).toURL().openConnection();
        c.setConnectTimeout(8000);
        c.setReadTimeout(8000);
        c.setInstanceFollowRedirects(false);
        c.setRequestMethod("POST");
        c.setRequestProperty("Content-Type", "text/plain");
        c.setRequestProperty("User-Agent", "QZI-Launcher");
        c.setDoOutput(true);
        try (var out = c.getOutputStream()) {
            out.write(body.getBytes(StandardCharsets.US_ASCII));
        }
        if (c.getResponseCode() != 200) throw new java.io.IOException("status " + c.getResponseCode());
        String s;
        try (var in = c.getInputStream()) {
            s = new String(in.readNBytes(1 << 20), StandardCharsets.US_ASCII);
        }
        Set<String> found = new HashSet<>();
        for (int i = 0; i + LENGTH <= s.length(); i += LENGTH) found.add(s.substring(i, i + LENGTH));
        return found;
    }
}
