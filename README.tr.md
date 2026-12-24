# Seismira

[![CI](https://github.com/Kamtasyaa/seismira/actions/workflows/ci.yml/badge.svg)](https://github.com/Kamtasyaa/seismira/actions/workflows/ci.yml)
[![Sürüm](https://img.shields.io/github/v/release/Kamtasyaa/seismira?filter=v*&label=s%C3%BCr%C3%BCm)](https://github.com/Kamtasyaa/seismira/releases/latest)
[![Lisans: GPL-3.0-or-later](https://img.shields.io/badge/lisans-GPL--3.0--or--later-blue)](LICENSE)
![Platformlar](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)

**Dünya haritası üzerinde çalışan, eğitim ve farkındalık amaçlı, bilimsel
temelli ve internetsiz bir deprem simülatörü.**

[English README](README.md)

![2023 Kahramanmaraş Mw 7,8 (P ve S dalgaları, erken uyarı, şehir şehir beliren Shindo kutuları), ardından 2011 Tōhoku tsunamisinin Pasifik'te yayılması](docs/images/demo.gif)

Haritada istediğiniz yere tıklayın (ya da 12 gerçek depremden birini
seçin), **Başlat**'a basın ve depremi canlı izleyin:

1. P ve S dalgaları merkez üssünden farklı renkte halkalar olarak yayılır.
2. Erken uyarı verilir; güçlü sarsıntı beklenen il / eyalet sınırları
   yanıp sönmeye başlar.
3. S dalgası bir şehre ulaşınca şehrin üstünde JMA Shindo (0–7) şiddet
   kutusu belirir; bölge sınırı şiddet rengine döner.
4. Sarsıntı bitince sıvılaşma ve heyelan riskli alanlar, tahmini bina
   hasarı, etkilenen hastaneler ve yollar görünür.
5. Denizdeki depremlerde kıyılar tsunami uyarı düzeyine göre renklenir,
   varış süreleri gösterilir.

![2023 Kahramanmaraş Mw 7,8: Shindo kutuları, il vurgusu, heyelan kareleri ve bildirimler](docs/images/kahramanmaras.png)

![2011 Tōhoku Mw 9,1: denizde yayılan tsunami dalgası, JMA kategorileriyle kıyı şeridi ve varış bildirimleri](docs/images/tohoku-tsunami.png)

> **Bu bir eğitim simülasyonudur.** Gerçek deprem bilgisi için AFAD,
> Kandilli, JMA veya USGS gibi resmi kurumları takip edin.

## Neden Seismira

- **Kaynaklı ve test edilmiş bilim.** Her formül yayımlanmış kaynağından
  alınır, kodda künyesi yazılır ve makaledeki örnek değerlerle birim
  testiyle denetlenir. Sonuçlar gerçek depremlerle karşılaştırılır
  ([`docs/dogrulama.md`](docs/dogrulama.md)).
- **Sıradan bir dizüstünde internetsiz çalışır.** Temel veri uygulamayla
  gelir; hesap, sunucu ya da takip yok. Dahili Intel grafikli bir
  dizüstünde geliştirildi.
- **Yalnızca sarsıntı değil.** Bina hasarı, kritik tesisler, yol
  kapanmaları ve hastaneye erişim, zemin yenilmesi ve tsunami tek
  senaryoda.
- **Mühendis ve öğrenciler için araçlar.** TBDY-2018 tasarım spektrumuyla
  tepki spektrumu, spektruma uyumlu yapay kayıt, ESHM20 ve GEM küresel
  tehlike haritaları, GeoTIFF / CSV / GeoJSON dışa aktarma ve
  yazdırılabilir rapor.

## Özellikler

### Deprem kaynağı ve yer hareketi

- **Sonlu fay modeli:** tek dikdörtgen düzlem ya da haritada çizilen çok
  parçalı fay izi (en çok 31 parça; NGA-West2 GC2 mesafeleri). Sığ
  kabuk, dalma-batma arayüzü ve levha içi depremler; Slab2 ile levha
  geometrisi önerisi. Kahramanmaraş, İzmit ve Ridgecrest senaryoları
  USGS'in çok parçalı kırılma izini kullanır.
- **Yer hareketi modelleri:** sığ kabukta dört NGA-West2 modelinin (ASK14,
  BSSA14, CB14, CY14) eşit ağırlıklı ortalaması; dalma-batmada bölgesel
  katsayılarla Parker vd. (2020). Model ağırlıkları sağ panelden
  değiştirilebilir, Akkar, Sandıkkaya ve Bommer (2014) Avrupa–Orta Doğu
  modeli eklenebilir.
- **Seyahat süresi ve zemin:** ak135 seyahat süreleri, USGS Vs30 zemin
  haritası.

### Şiddet ve uyarı

- JMA Shindo (0–7) ya da MMI (Worden vd. 2012), şehir kutuları, il /
  eyalet vurgusu, ±1σ belirsizlik aralığı.
- Varsayımsal deprem erken uyarısı (JMA ölçütü) ve bildirim akışı.

### Etkiler

- **Bina hasarı:** Türkiye ve Avrupa için ESRM20 (hasar durumları);
  Japonya, ABD, Meksika ve dünyanın geri kalanı için GEM bina stoku ve
  zafiyet modelleri (ortalama hasar oranı; veri paketinde ayrı klasör,
  CC BY-NC-SA).
- **Kritik tesisler:** dünya genelinde hastane, köprü, viyadük, baraj,
  trafo merkezi ve doğalgaz hatlarında tahmini sarsıntı (OpenStreetMap);
  türe göre özet, sıralı liste, CSV, haritada işaretler.
- **Yollar ve hastaneye erişim:** köprü ve tünel hasarı, sıvılaşma,
  heyelan ve fay atımıyla kapanması olası yollar; şehirlerden en yakın
  hastaneye süre (deprem öncesi / sonrası) ve yol ağından kopan
  hastaneler (dünya yol ağı, OpenStreetMap; yöntem Hazus).
- **Zemin yenilmesi:** sıvılaşma (Zhu vd. 2017) ve heyelan (Nowicki
  Jessee vd. 2018), USGS sarı uyarı eşiğiyle ~25 km'lik kareler.
- **Tsunami:** Okada (1985) taban deformasyonu, fast marching varış
  süreleri, yakın alan tırmanması (Riquelme vd. 2015), JMA
  kategorileriyle kıyı şeridi. Dalganın kendisi de haritada denizde
  yayılır (GPU'da doğrusal uzun dalga denklemleri; DART şamandıra
  kayıtlarıyla karşılaştırıldı).

### Mühendis ve araştırmacılar için

- **Tepki spektrumu:** haritada sağ tıklanan noktada %5 sönümlü spektrum
  (0,02–6 s, medyan ve ±1σ), kullanıcının girdiği S_S / S_1 ile TBDY-2018
  yatay elastik tasarım spektrumuyla üst üste; CSV kaydı.
- **Yapay ivme kaydı:** senaryo tahminine ya da TBDY spektrumuna uyumlu
  rastgele fazlı kayıt (ETABS / SAP2000 için zaman–ivme .txt). Eğitim ve
  ön inceleme içindir; TBDY-2018 2.5.1 gereği tasarımda gerçek kayıtlar
  önceliklidir.
- **Tehlike haritası (ESHM20, GEM):** Avrupa ve Türkiye için 50 yılda %10
  ve %2 aşılma olasılıklı PGA ve spektral ivme (ESHM20); tepki
  spektrumunda eş tehlike spektrumu. Tüm dünya için GEM Küresel Sismik
  Tehlike Haritası 2023.1'den 50 yılda %10 PGA (ticari olmayan lisans,
  ayrı klasörde).
- **Toplu senaryo:** bir fay üzerinde büyüklük aralığında çok sayıda
  deprem, ortalama ve en kötü şiddet haritası.
- **Kendi verin:** fay izi (GeoJSON), Vs30 zemin haritası (GeoTIFF) ve
  bina envanteri (CSV) Veri menüsünden, dosya yoluyla ya da
  sürükle-bırakla yüklenebilir.
- **Dışa aktarma:** sarsıntı haritaları GeoTIFF (JMA şiddeti, PGV, PGA),
  şehir / bölge tabloları CSV, fay izi ve zemin yenilmesi GeoJSON
  (EPSG:4326; QGIS / ArcGIS).
- **Otomatik rapor:** Markdown ve tarayıcıda yazdırılabilir HTML (PDF
  için "Yazdır"): deprem, en çok etkilenen şehirler ve iller, hasar,
  zemin yenilmesi, tsunami, erken uyarı, sınırlar, kaynaklar.

### Gerçek depremler (isteğe bağlı, internet)

USGS, EMSC ve AFAD'dan son 30 günün, Kandilli Rasathanesi'nden (KOERI) son 500
depremi ve Kandilli kataloğundan 1900'den bu yana Türkiye ve çevresindeki
depremler (yıl aralığıyla). Seçilen deprem senaryo olarak yüklenebilir (USGS'te ShakeMap
kırılma modelinden çok parçalı iz ya da fay düzlemi, kırılmaya uyan
moment tensörü düzlemi, Slab2 ile ortam tahmini) ve ShakeMap istasyon
kayıtlarıyla karşılaştırılabilir. Uygulama yalnızca istendiğinde
internete bağlanır.

### Arayüz

- Türkçe, İngilizce, Almanca, İspanyolca ve Japonca arayüz (son üçü anadili
  olan biri tarafından henüz kontrol edilmedi); koyu, açık ya da sistemi
  izleyen tema; çok yazı sistemli metin
  (gömülü Noto yazı tipleri), WCAG AA kontrastı, "hareketi azalt" ayarı,
  kalite ayarı.
- Yakınlaşınca ayrıntılı kıyı çizgisi (OpenStreetMap, dünya geneli).
- Türkiye harita altlığı: yakınlaşınca demiryolları (OpenStreetMap);
  bölge kartında tıklanan noktanın ilçesi.
- Simülasyonu hareketli GIF ya da `ffmpeg` kuruluysa MP4 olarak kaydetme
  (Görünüm → Simülasyonu kaydet).
- Ekran görüntüsü (F12, ~/Seismira), klavye kısayolları (F1) ve ilk
  açılışta kısa tanıtım turu.

### 12 hazır senaryo (doğrulama depremleri)

2023 Kahramanmaraş, 1999 İzmit, 1999 Düzce, 2020 Elazığ, 2020 Sisam,
2016 Kumamoto, 1995 Kobe, 2019 Ridgecrest, 2011 Tōhoku, 2024 Noto,
2010 Maule, 2017 Puebla.

## İndirme

Windows, macOS (Apple Silicon ve Intel) ve Linux için hazır paketler
[Sürümler](https://github.com/Kamtasyaa/seismira/releases/latest)
sayfasında (her biri ~0,75 GB). Arşivi açıp `seismira` dosyasını
çalıştırmanız yeterli; ayrıntılar arşivdeki `KURULUM.txt` dosyasında.
Dünya yol ağı (~1,09 GB) GitHub'ın dosya başına 2 GiB sınırı yüzünden
ayrı dosyadır; uygulamada Veri → Yollar ve hastaneye erişim penceresinden
tek tıkla indirilir.

Uygulama **imzasızdır** (kod imzalama ücretli): Windows'ta "Ek bilgi →
Yine de çalıştır", macOS'ta Sistem Ayarları → Gizlilik ve Güvenlik →
"Yine de Aç".

Windows sürümü CI'da derlenip test ediliyor; gerçek Windows
bilgisayarlarda denemeler yeni başladı ve bilinen sorunlar var. Sorun
görürseniz log dosyasıyla (bkz. `KURULUM.txt`) bir issue açın.

## Kaynaktan derleme

```bash
python3 scripts/prepare_data.py   # veri (bir kez)
cargo run --release -p seismira-app
```

İsteğe bağlı veriler:

| Komut | Ne ekler |
|---|---|
| `python3 scripts/prepare_data.py --ground` | Zemin yenilmesi katmanları (~3,6 GB indirme) |
| `python3 scripts/prepare_data.py --gem` | GEM paketi (CC BY-NC-SA, ticari kullanım yok) |
| `python3 scripts/prepare_data.py --infra --roads` | Kritik tesisler ve yol ağı (OpenStreetMap, ~90 GB indirme) |
| `python3 scripts/package_data.py <sürüm>` | Dağıtım veri paketi |

## Eklenecekler

Planlanan özellikler, önceliğe göre. Sıra ve zamanlama kesin değildir.

- Görsel iyileştirmeler: harita stili, panel düzeni, yumuşak geçişler.

## Veriler ve lisanslar

Her veri setinin kaynağı, lisansı ve atfı
[`data/SOURCES.toml`](data/SOURCES.toml) dosyasında ve uygulamada Yardım →
Veri kaynakları ve lisanslar sayfasında. Bazı veri setleri açıkça yeniden
dağıtılabilir değil; kurumlardan istenen izinler ve durumları
[`docs/data-requests.md`](docs/data-requests.md) dosyasında.

## Lisans

Kod: GPL-3.0-or-later (bkz. [`LICENSE`](LICENSE)). Veriler kendi
lisanslarıyla dağıtılır; ayrıntı `data/SOURCES.toml` ve `docs/veri.md`.
GEM paketiyle dağıtılan sürüm satılamaz (CC BY-NC-SA).
