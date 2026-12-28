import type { Lang } from './text';

export const legalPath = { en: '/privacy/', es: '/es/privacidad/' } satisfies Record<Lang, string>;

/** Paragraphs are text, with commands between backticks; pairs are who and why. */
type Block = string | [string, string][];
interface Legal {
  title: string;
  description: string;
  updated: string;
  short: string;
  back: string;
  sections: { id: string; title: string; parts: { title: string; blocks: Block[] }[] }[];
  contact: { title: string; before: string; form: string; formUrl: string; middle: string; issues: string; after: string };
}

const en: Legal = {
  title: 'Privacy and terms',
  description: 'What wa-export does with your data, who it connects to, and the conditions for using it.',
  updated: 'Updated on 28 December 2026',
  short:
    'wa-export runs on your computer. We do not receive your chats, your files, your contacts or how you use the app: there is no account and no server of ours in between.',
  back: 'Back to the start',
  sections: [
    {
      id: 'privacy',
      title: 'Privacy',
      parts: [
        {
          title: 'What the app saves',
          blocks: [
            'The link to your account, your messages and the transcripts are saved in a private folder of your user, and the chats you export in another one. None of it is encrypted: whoever can open your files can read them.',
            'To delete it, run `wa-export logout --all`, which removes the link, the messages and the transcripts. Then delete the exported chats yourself, and remove the computer from Linked devices on your phone.',
            'The app also writes a log with times and counts, without names, numbers or messages. It stays on your computer unless you decide to share it.',
          ],
        },
        {
          title: 'Who the app connects to',
          blocks: [
            [
              ['WhatsApp', 'To link your account and receive your messages and files, like any linked device.'],
              ['GitHub', 'From version 0.3.0, once a day at most, to ask for the number of the latest version. You can turn it off.'],
              ['GitHub, PyPI and Hugging Face', 'Only if you choose to turn audio into text on your computer, to download what that needs. Your audio is not sent.'],
              ['A transcription server', 'Only if you set one up yourself. That server receives your audio.'],
            ],
            'Each of them sees your IP address, as with any download, and has its own privacy policy.',
            'When you get files from your phone, they go straight to your computer through your own network. That connection is not encrypted, so use a network you trust.',
          ],
        },
        {
          title: 'If you use it with an AI agent',
          blocks: ['What the agent reads is sent to the company behind it, with the messages other people wrote to you. wa-export cannot control that.'],
        },
        {
          title: 'This page',
          blocks: [
            'It has no accounts, forms or ads, and we do not count visits. Cloudflare delivers it: it processes your IP address and browser details to send you the page and protect it, and may save a technical cookie to tell people from bots. The example chat remembers its theme and volume in your browser.',
          ],
        },
      ],
    },
    {
      id: 'terms',
      title: 'Terms',
      parts: [
        {
          title: 'Not an official app',
          blocks: [
            'wa-export has no relation with WhatsApp or Meta. WhatsApp\'s terms do not allow unofficial apps, and it could restrict or close your account. Using it is your decision and at your own risk.',
          ],
        },
        {
          title: 'Only your own account',
          blocks: [
            'Use it only with your own account. Do not link the account of another person without their permission, and do not use it to spy on anyone.',
            'Your chats also have messages, photos and voices of other people. What you do with an export, such as sharing or publishing it, is your responsibility and may be regulated by the laws of your country.',
          ],
        },
        {
          title: 'No warranty',
          blocks: [
            'The app is free and open source, under the MIT license: you can use it, copy it and change it. It is provided as it is, without warranties, and we are not liable for damages from using it.',
            'An export can be missing messages or files. Check it before you delete anything from your phone.',
          ],
        },
        {
          title: 'Changes',
          blocks: ['If this page changes, the date at the top changes too. All its earlier versions are public in the code.'],
        },
      ],
    },
  ],
  contact: {
    title: 'Questions',
    before: 'Write to us through ',
    form: 'zar.software',
    formUrl: 'https://zar.software/en/contact',
    middle: ' or open ',
    issues: 'an issue on GitHub',
    after: '. Issues are public: do not include your chats in them.',
  },
};

const es: Legal = {
  title: 'Privacidad y términos',
  description: 'Qué hace wa-export con tus datos, con quién se conecta y las condiciones para usarla.',
  updated: 'Actualizado el 28 de diciembre de 2026',
  short:
    'wa-export funciona en tu computadora. No recibimos tus chats, tus archivos, tus contactos ni cómo usas la app: no hay cuenta ni un servidor nuestro en medio.',
  back: 'Volver al inicio',
  sections: [
    {
      id: 'privacidad',
      title: 'Privacidad',
      parts: [
        {
          title: 'Qué guarda la app',
          blocks: [
            'El vínculo con tu cuenta, tus mensajes y las transcripciones se guardan en una carpeta privada de tu usuario, y los chats que exportas en otra. Nada de eso está cifrado: quien pueda abrir tus archivos puede leerlos.',
            'Para borrarlo, usa `wa-export logout --all`, que elimina el vínculo, los mensajes y las transcripciones. Después borra tú los chats exportados y quita la computadora de Dispositivos vinculados en tu teléfono.',
            'La app también escribe un registro con tiempos y cantidades, sin nombres, números ni mensajes. Se queda en tu computadora, a menos que tú decidas compartirlo.',
          ],
        },
        {
          title: 'Con quién se conecta la app',
          blocks: [
            [
              ['WhatsApp', 'Para vincular tu cuenta y recibir tus mensajes y archivos, como cualquier dispositivo vinculado.'],
              ['GitHub', 'Desde la versión 0.3.0, una vez al día como máximo, para preguntar el número de la última versión. Puedes desactivarlo.'],
              ['GitHub, PyPI y Hugging Face', 'Solo si eliges pasar audios a texto en tu computadora, para descargar lo que eso necesita. Tus audios no se envían.'],
              ['Un servidor de transcripción', 'Solo si tú configuras uno. Ese servidor recibe tus audios.'],
            ],
            'Cada uno ve tu dirección IP, como en cualquier descarga, y tiene su propia política de privacidad.',
            'Cuando traes archivos de tu teléfono, van directo a tu computadora por tu propia red. Esa conexión no está cifrada, así que usa una red de confianza.',
          ],
        },
        {
          title: 'Si la usas con un agente de IA',
          blocks: ['Lo que el agente lee se envía a la empresa que lo ofrece, junto con los mensajes que otras personas te escribieron. wa-export no puede controlar eso.'],
        },
        {
          title: 'Esta página',
          blocks: [
            'No tiene cuentas, formularios ni anuncios, y no contamos las visitas. La entrega Cloudflare, que procesa tu dirección IP y datos de tu navegador para enviarte la página y protegerla, y puede guardar una cookie técnica para distinguir personas de bots. El chat de ejemplo recuerda su tema y volumen en tu navegador.',
          ],
        },
      ],
    },
    {
      id: 'terminos',
      title: 'Términos',
      parts: [
        {
          title: 'No es una app oficial',
          blocks: [
            'wa-export no tiene relación con WhatsApp ni con Meta. Los términos de WhatsApp no permiten apps no oficiales, y podría restringir o cerrar tu cuenta. Usarla es tu decisión y bajo tu propio riesgo.',
          ],
        },
        {
          title: 'Solo con tu propia cuenta',
          blocks: [
            'Úsala solo con tu propia cuenta. No vincules la cuenta de otra persona sin su permiso ni la uses para espiar a nadie.',
            'Tus chats también tienen mensajes, fotos y voces de otras personas. Lo que hagas con una exportación, como compartirla o publicarla, es tu responsabilidad y puede estar regulado por las leyes de tu país.',
          ],
        },
        {
          title: 'Sin garantía',
          blocks: [
            'La app es gratis y de código abierto, con la licencia MIT: puedes usarla, copiarla y cambiarla. Se ofrece tal como está, sin garantías, y no respondemos por daños derivados de su uso.',
            'A una exportación le pueden faltar mensajes o archivos. Revísala antes de borrar algo de tu teléfono.',
          ],
        },
        {
          title: 'Cambios',
          blocks: ['Si esta página cambia, también cambia la fecha de arriba. Todas sus versiones anteriores son públicas en el código.'],
        },
      ],
    },
  ],
  contact: {
    title: 'Preguntas',
    before: 'Escríbenos desde ',
    form: 'zar.software',
    formUrl: 'https://zar.software/contacto',
    middle: ' o abre ',
    issues: 'un issue en GitHub',
    after: '. Los issues son públicos: no incluyas ahí tus chats.',
  },
};

export const legal = { en, es };
