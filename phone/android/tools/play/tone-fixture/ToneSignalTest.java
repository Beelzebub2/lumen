package dev.phonedesksync.playfixture.tone;

public final class ToneSignalTest {
    public static void main(String[] args) {
        short[] wave = ToneSignal.samples();
        if (wave.length != 48000 || wave[0] != 0) throw new AssertionError("length/phase");
        long squares = 0;
        int rises = 0;
        int peak = 0;
        for (int i = 0; i < wave.length; i++) {
            int v = wave[i];
            peak = Math.max(peak, Math.abs(v));
            squares += (long)v * v;
            if (wave[(i + wave.length - 1) % wave.length] < 0 && v >= 0) rises++;
        }
        double rms = Math.sqrt((double)squares / wave.length) / Short.MAX_VALUE;
        if (rises != 997 || Math.abs(rms - 0.12 / Math.sqrt(2.0)) > 0.00005 || peak > 3933) {
            throw new AssertionError("tone frequency, RMS or peak mismatch");
        }
        System.out.println("997 Hz cyclic synthetic tone: frequency, RMS, peak and phase passed");
    }
}
