export type Lang = 'en' | 'es';

const REPO = 'https://github.com/thedackss/wa-export';
export const links = {
  repo: REPO,
  windows: `${REPO}/releases/latest/download/wa-export-windows.exe`,
  linux: `${REPO}/releases/latest/download/wa-export-linux`,
  guide: `${REPO}#readme`,
  installWindows: 'irm https://wa.zar.software/install.ps1 | iex',
  installLinux: 'curl -fsSL https://wa.zar.software/install.sh | sh',
};

const en = {
  title: 'wa-export: save your WhatsApp chats as a page you can read offline',
  description:
    'Free, open source app that turns your WhatsApp chats into pages on your computer, with photos, files and voice notes written out as text.',
  headline: ['Your WhatsApp chats, saved ', 'on your computer'],
  intro:
    'wa-export turns a whole chat into a page that opens without internet: messages, photos, files and voice notes, with what they say written below.',
  windows: 'Download for Windows',
  linux: 'Download for Linux',
  terms: 'For computers. Free and open source. Not an official WhatsApp app.',
  demoTitle: 'Example of an exported chat',
  demoLabel: 'Invented chat, real export',
  demoTry: 'Try it: play a voice note, open a photo or search for "coffee".',
  demoOpen: 'Open full size',
  howTitle: 'Three steps',
  steps: [
    ['Scan the QR code', 'Open the app and link it from your phone, the same way as WhatsApp Web.'],
    ['Choose a chat', 'Find it by name or number, or export all of them at once.'],
    ['Open the page', 'It is a folder of yours. Read it in any browser, copy it to a USB drive or keep it as a backup.'],
  ],
  screenLabel: 'The app in a terminal, with a list of invented chats',
  screen: { connected: 'Connected', by: 'by', searchLabel: 'Search', header: 'LAST MESSAGE  MESSAGES  FILES  NAME', search: 'type a name or number', chats: ['Oaxaca trip', 'Nora', 'Dad'], archived: ['Apartment 4B'], archivedTitle: 'ARCHIVED', exportAll: 'Export all 4 chats' },
  keepsTitle: 'What you get',
  keeps: [
    ['Voice notes as text', 'They are transcribed on your own computer, so you can read them and search them. The app downloads what it needs the first time.'],
    ['A search that finds everything', 'Words in messages, captions, file names and voice notes, with or without accents.'],
    ['Older messages', 'The app asks your phone for messages from before you linked it.'],
    ['Files WhatsApp already deleted', 'Its servers drop files after a few weeks. If your Android phone still has them, scan a code and they go back to their place in the chat.'],
    ['Formats that last', 'A web page to read, plus Markdown and JSON if you want to do something else with your messages.'],
  ],
  timesTitle: 'How long it takes',
  timesIntro: 'Measured with real chats on a Windows computer and an Android phone. They were old chats, which is the slow case.',
  times: [
    ['10 min', 'Downloading 5 chats', '1,178 messages and 402 files. WhatsApp had already deleted most of the files, so the app had to ask the phone for each of those.'],
    ['4.5 min', 'Getting 211 deleted files from the phone', 'It found them among 13,608 files. Checking every single one took 14 minutes and found 2 more.'],
    ['23 s', 'Writing 41 voice notes and videos as text', 'At the best quality, with an NVIDIA RTX 5080 graphics card. Without a graphics card it also works, but it takes longer.'],
  ],
  timesResult: 'In the end, those 5 chats had 357 of their 402 files. Almost all the others were no longer on the phone either.',
  privacyTitle: 'Your messages never reach us',
  privacy: [
    'The app connects your computer directly to WhatsApp. There is no account to create, no server of ours in between and no usage tracking.',
    'The code is public, so anyone can check it.',
  ],
  code: 'See the code',
  beforeTitle: 'Before you use it',
  questions: [
    ['Can WhatsApp restrict my account?', 'It is possible. This is an unofficial app and WhatsApp\'s terms do not allow them. It only reads your chats and never sends messages to anyone, but the risk is not zero. Use it only with your own account.'],
    ['Why does Windows show a warning?', 'The app is new and is not signed, so Windows does not know it yet. Choose "More info" and then "Run anyway". If you prefer, you can build it yourself from the code.'],
    ['Will I get all my old photos?', 'Not always. Photos from the last few weeks usually download without problems. Older ones depend on your phone still having them.'],
    ['Does it work with iPhone?', 'Linking should work the same, but it has only been tested with Android. Recovering deleted files from the phone works only with Android.'],
    ['How do I unlink it?', 'On your phone, open Linked devices, choose the computer and log out. What you already exported stays with you.'],
  ],
  getTitle: 'Get wa-export',
  get: [
    ['Windows', 'Open the file, there is nothing to install. Make the window large so the QR code fits.', 'Or install or update it with one command in PowerShell. It also adds it to the Start menu:'],
    ['Linux', 'For 64-bit computers. One command in a terminal installs or updates it, and then you open it by typing wa-export.', 'Or [download the file] and make it executable.'],
  ],
  update: ['Already have it?', 'Close the app and run the same command to get the latest version. Your chats and your session stay as they are.'],
  guide: 'Full guide and other ways to install it',
  footer: 'Not affiliated with WhatsApp or Meta.',
  madeBy: 'Made by',
  copy: 'Copy the command',
  copied: 'Copied',
  missing: {
    title: 'Page not found',
    bubble: 'This page was deleted',
    body: 'Or maybe it was never here. The address may have a typo, or the link may be old.',
    back: 'Go to the start',
  },
  switchTo: 'Español',
  switchLabel: 'Ver esta página en español',
};

const es: typeof en = {
  title: 'wa-export: guarda tus chats de WhatsApp en una página sin internet',
  description:
    'App gratis y de código abierto que convierte tus chats de WhatsApp en páginas en tu computadora, con fotos, archivos y los audios escritos en texto.',
  headline: ['Tus chats de WhatsApp, guardados ', 'en tu computadora'],
  intro:
    'wa-export convierte un chat completo en una página que abre sin internet: mensajes, fotos, archivos y audios, con lo que dicen escrito debajo.',
  windows: 'Descargar para Windows',
  linux: 'Descargar para Linux',
  terms: 'Para computadora. Gratis y de código abierto. No es una app oficial de WhatsApp.',
  demoTitle: 'Ejemplo de un chat exportado',
  demoLabel: 'Chat inventado, exportación real',
  demoTry: 'Pruébalo: escucha un audio, abre una foto o busca "café".',
  demoOpen: 'Abrir en grande',
  howTitle: 'Tres pasos',
  steps: [
    ['Escanea el código QR', 'Abre la app y vincúlala desde tu teléfono, igual que WhatsApp Web.'],
    ['Elige un chat', 'Búscalo por nombre o número, o exporta todos de una vez.'],
    ['Abre la página', 'Es una carpeta tuya. Léela en cualquier navegador, cópiala a una USB o guárdala como respaldo.'],
  ],
  screenLabel: 'La app en una terminal, con una lista de chats inventados',
  screen: { connected: 'Conectado', by: 'por', searchLabel: 'Buscar', header: 'ÚLTIMO MSJ    MENSAJES  ARCH.  NOMBRE', search: 'escribe un nombre o número', chats: ['Viaje a Oaxaca', 'Lucía', 'Papá'], archived: ['Depto 4B'], archivedTitle: 'ARCHIVADOS', exportAll: 'Exportar los 4 chats' },
  keepsTitle: 'Qué obtienes',
  keeps: [
    ['Los audios en texto', 'Se transcriben en tu propia computadora, para que puedas leerlos y buscar en ellos. La app descarga lo necesario la primera vez.'],
    ['Una búsqueda que encuentra todo', 'Palabras en mensajes, fotos, nombres de archivo y audios, con o sin acentos.'],
    ['Mensajes anteriores', 'La app le pide a tu teléfono los mensajes de antes de vincularla.'],
    ['Archivos que WhatsApp ya borró', 'Sus servidores eliminan los archivos después de unas semanas. Si tu Android todavía los tiene, escaneas un código y vuelven a su lugar en el chat.'],
    ['Formatos que duran', 'Una página web para leer, y también Markdown y JSON por si quieres hacer algo más con tus mensajes.'],
  ],
  timesTitle: 'Cuánto tarda',
  timesIntro: 'Medido con chats reales, en una computadora con Windows y un teléfono Android. Eran chats viejos, que es el caso lento.',
  times: [
    ['10 min', 'Descargar 5 chats', '1,178 mensajes y 402 archivos. WhatsApp ya había borrado la mayoría de los archivos, así que la app tuvo que pedirle al teléfono cada uno de esos.'],
    ['4.5 min', 'Traer 211 archivos borrados desde el teléfono', 'Los encontró entre 13,608 archivos. Revisarlos todos tomó 14 minutos y encontró 2 más.'],
    ['23 s', 'Pasar a texto 41 audios y videos', 'Con la mejor calidad y una tarjeta gráfica NVIDIA RTX 5080. Sin tarjeta gráfica también funciona, pero tarda más.'],
  ],
  timesResult: 'Al final, esos 5 chats quedaron con 357 de sus 402 archivos. Casi todos los demás ya no estaban tampoco en el teléfono.',
  privacyTitle: 'Tus mensajes nunca llegan a nosotros',
  privacy: [
    'La app conecta tu computadora directo con WhatsApp. No hay cuenta que crear, ni un servidor nuestro en medio, ni registro de lo que haces.',
    'El código es público, así que cualquiera puede revisarlo.',
  ],
  code: 'Ver el código',
  beforeTitle: 'Antes de usarla',
  questions: [
    ['¿WhatsApp puede restringir mi cuenta?', 'Es posible. Esta app no es oficial y los términos de WhatsApp no las permiten. Solo lee tus chats y nunca le envía mensajes a nadie, pero el riesgo no es cero. Úsala solo con tu propia cuenta.'],
    ['¿Por qué Windows muestra una advertencia?', 'La app es nueva y no está firmada, así que Windows todavía no la conoce. Elige "Más información" y luego "Ejecutar de todas formas". Si lo prefieres, puedes compilarla tú desde el código.'],
    ['¿Voy a recuperar todas mis fotos viejas?', 'No siempre. Las fotos de las últimas semanas normalmente se descargan sin problema. Las más viejas dependen de que tu teléfono todavía las tenga.'],
    ['¿Funciona con iPhone?', 'Vincularla debería funcionar igual, pero solo la hemos probado con Android. Recuperar archivos borrados desde el teléfono solo funciona con Android.'],
    ['¿Cómo la desvinculo?', 'En tu teléfono abre Dispositivos vinculados, elige la computadora y cierra la sesión. Lo que ya exportaste se queda contigo.'],
  ],
  getTitle: 'Descarga wa-export',
  get: [
    ['Windows', 'Abre el archivo, no hay nada que instalar. Agranda la ventana para que quepa el código QR.', 'O instálala o actualízala con un comando en PowerShell. También la agrega al menú Inicio:'],
    ['Linux', 'Para computadoras de 64 bits. Un comando en la terminal la instala o actualiza, y luego la abres escribiendo wa-export.', 'O [descarga el archivo] y dale permiso de ejecución.'],
  ],
  update: ['¿Ya la tienes?', 'Cierra la app y usa el mismo comando para tener la última versión. Tus chats y tu sesión se quedan como están.'],
  guide: 'Guía completa y otras formas de instalarla',
  footer: 'Sin relación con WhatsApp ni Meta.',
  madeBy: 'Hecho por',
  copy: 'Copiar el comando',
  copied: 'Copiado',
  missing: {
    title: 'Página no encontrada',
    bubble: 'Se eliminó esta página',
    body: 'O quizá nunca estuvo aquí. Puede que la dirección tenga un error o que el enlace sea viejo.',
    back: 'Ir al inicio',
  },
  switchTo: 'English',
  switchLabel: 'See this page in English',
};

export const text = { en, es };
export const home = (lang: Lang) => (lang === 'en' ? '/' : '/es/');
