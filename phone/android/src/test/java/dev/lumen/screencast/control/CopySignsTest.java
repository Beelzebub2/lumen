package dev.lumen.screencast.control;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class CopySignsTest {

    private static boolean english(String name) {
        return CopySigns.button(name, "Copy", "Cut");
    }

    @Test
    public void buttonsThatCopyAreRecognised() {
        assertTrue(english("Copy"));
        assertTrue(english("COPY"));
        assertTrue(english("Copy link"));
        assertTrue(english("Cut"));
        assertTrue(CopySigns.button("Copiar ligação", "Copiar", "Cortar"));
        assertTrue(CopySigns.button("Link kopieren", "Kopieren", "Ausschneiden"));
        assertTrue(CopySigns.button("复制链接", "复制", "剪切"));
        assertTrue("an English app on a Portuguese phone", CopySigns.button("Copy", "Copiar", "Cortar"));
        assertTrue("a Portuguese app on an English phone", english("Copiar IBAN"));
    }

    @Test
    public void otherButtonsAreNot() {
        assertFalse(english(null));
        assertFalse(english(""));
        assertFalse(english("Paste"));
        assertFalse(english("Copyright"));
        assertFalse(english("Photocopy"));
        assertFalse(english("Fotokopieren"));
        assertFalse(english("Cut video"));
        assertFalse("a message in a chat", english("Can you copy the keys for Ana before Friday, please?"));
    }

    @Test
    public void messagesThatSaySomethingWasCopiedAreRecognised() {
        assertTrue(CopySigns.message("Text copied"));
        assertTrue(CopySigns.message("Copied to clipboard."));
        assertTrue(CopySigns.message("Copiado para a área de transferência"));
        assertTrue(CopySigns.message("Ligação copiada"));
        assertTrue(CopySigns.message("Texte copié"));
        assertTrue(CopySigns.message("In die Zwischenablage kopiert"));
        assertTrue(CopySigns.message("Скопировано"));
        assertTrue(CopySigns.message("已复制"));
        assertTrue(CopySigns.message("コピーしました"));
    }

    /** What Android's own screens announce after a copy (clipboard_text_copied), in every language they speak. */
    @Test
    public void androidsOwnMessageIsRecognisedInEveryLanguage() {
        String[] said = {
            "Teks is gekopieer", "ጽሁፍ ተቀድቷል", "تم نسخ النص.", "পাঠ প্ৰতিলিপি কৰা হ’ল", "Mətn kopyalanıb",
            "Tekst je kopiran", "Тэкст скапіраваны", "Текстът е копиран", "টেক্সট কপি করা হয়েছে",
            "El text s'ha copiat", "Text byl zkopírován", "Teksten blev kopieret", "Text kopiert",
            "Το κείμενο αντιγράφηκε", "Text copied",
            "‎‏‎‎‎‎‎‏‎‏‏‏‎‎‎‎‎‎‏‎‎‏‎‎‎‎‏‏‏‏‏‏‏‏‎‎‎‏‏‎‏‏‎‎‏‎‎‏‏‏‎‏‎‎‎‎‎‎‎‏‎‎‏‏‎‏‎‎‏‏‎‎‎‏‏‎‏‏‎‏‎‎‏‎‏‏‎‎‏‎‏‎‎‏‏‏‎Text copied‎‏‎‎‏‎",
            "Se copió el texto", "Texto copiado", "Tekst kopeeriti", "Kopiatu da testua", "نوشتار کپی شد",
            "Teksti kopioitu", "Texte copié", "ટેક્સ્ટ કૉપિ કરી", "टेक्स्ट कॉपी किया गया", "Szöveg másolva",
            "Տեքստը պատճենվեց", "Teks disalin", "Texti afritaður", "Testo copiato", "הטקסט הועתק", "テキストをコピーしました",
            "ტექსტი დაკოპირდა", "Мәтін көшірілді.", "បាន​ចម្លង​អត្ថបទ", "ಪಠ್ಯವನ್ನು ನಕಲಿಸಲಾಗಿದೆ", "텍스트 복사됨",
            "Текст көчүрүлдү", "ສຳເນົາຂໍ້ຄວາມແລ້ວ", "Tekstas nukopijuotas", "Teksts ir nokopēts",
            "Текстот е копиран", "ടെക്‌സ്റ്റ് പകർത്തി", "Текстийг хуулсан", "मजकूर कॉपी केला",
            "စာသားကို မိတ္တူကူးပြီးပြီ", "Teksten er kopiert", "टेक्स्ट कपी गरिएको छ", "Tekst gekopieerd",
            "ଟେକ୍ସଟ କପି କରାଯାଇଛି", "ਲਿਖਤ ਕਾਪੀ ਕੀਤੀ ਗਈ", "Tekst został skopiowany", "Textul a fost copiat",
            "Текст скопирован", "පෙළ පිටපත් කරන ලදී", "Text bol skopírovaný", "Besedilo je kopirano",
            "Teksti u kopjua", "Текст је копиран", "Texten har kopierats", "Maandishi yamenakiliwa",
            "வார்த்தைகள் நகலெடுக்கப்பட்டன", "టెక్స్ట్ కాపీ చేయబడింది", "คัดลอกข้อความแล้ว", "Nakopya ang text",
            "Metin kopyalandı", "Текст скопійовано", "متن کاپی ہو گیا", "Matndan nuxsa olindi",
            "Đã sao chép văn bản", "文本已复制", "已複製文字", "Umbhalo ukopishiwe",
        };
        for (String text : said) assertTrue(text, CopySigns.message(text));
    }

    @Test
    public void otherMessagesAreNot() {
        assertFalse(CopySigns.message(null));
        assertFalse(CopySigns.message("Saved"));
        assertFalse(CopySigns.message("Press back again to exit"));
        assertFalse(CopySigns.message("Lumen pasted from your clipboard"));
        assertFalse(CopySigns.message("Photocopied"));
    }

    @Test
    public void clipboardOverlayAndBannerWindowClassesAreRecognised() {
        assertTrue(CopySigns.windowClass("com.android.systemui.clipboardoverlay.ClipboardOverlayView"));
        assertTrue(CopySigns.windowClass("com.samsung.android.honeyboard.clipboard.ClipboardPopup"));
        assertFalse(CopySigns.windowClass("com.google.android.material.snackbar.Snackbar$SnackbarLayout"));
        assertFalse(CopySigns.windowClass("android.widget.Toast"));
        assertTrue(CopySigns.message("Copied to your connected devices"));
        assertFalse(CopySigns.windowClass(null));
        assertFalse(CopySigns.windowClass(""));
        assertFalse(CopySigns.windowClass("android.widget.FrameLayout"));
        assertFalse(CopySigns.windowClass("com.android.systemui.volume.VolumeDialog"));
        assertFalse(CopySigns.windowClass("com.android.systemui.qs.QSPanel"));
    }
}
