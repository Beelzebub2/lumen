import java.io.OutputStream;
import java.nio.file.Path;
import java.security.CodeSigner;
import java.security.MessageDigest;
import java.util.HexFormat;
import java.util.Locale;
import java.util.jar.JarFile;
import java.util.regex.Pattern;

/** Verify the signer of every payload member; checking a single certificate in META-INF is not enough. */
class VerifyJar {
    private static final Pattern META_SIGNATURE = Pattern.compile("META-INF/(MANIFEST\\.MF|[^/]+\\.(SF|RSA|DSA|EC)|SIG-[^/]+)");

    public static void main(String[] args) throws Exception {
        boolean unsigned = args[1].equals("unsigned");
        try (JarFile jar = new JarFile(Path.of(args[0]).toFile(), true)) {
            var entries = jar.entries();
            int payloads = 0;
            while (entries.hasMoreElements()) {
                var entry = entries.nextElement();
                if (entry.isDirectory()) continue;
                String name = entry.getName().toUpperCase(Locale.ROOT);
                if (META_SIGNATURE.matcher(name).matches()) {
                    if (unsigned && !name.equals("META-INF/MANIFEST.MF")) throw new SecurityException("Unexpected signature");
                    continue;
                }
                try (var in = jar.getInputStream(entry)) { in.transferTo(OutputStream.nullOutputStream()); }
                CodeSigner[] signers = entry.getCodeSigners();
                if (unsigned) {
                    if (signers != null) throw new SecurityException("Unexpected signer");
                } else {
                    if (signers == null || signers.length != 1) throw new SecurityException("Missing/multiple signers: " + name);
                    byte[] leaf = signers[0].getSignerCertPath().getCertificates().get(0).getEncoded();
                    String digest = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(leaf));
                    if (!digest.equals(args[1])) throw new SecurityException("Wrong upload certificate");
                }
                payloads++;
            }
            if (payloads == 0) throw new SecurityException("Empty bundle");
        }
    }
}
