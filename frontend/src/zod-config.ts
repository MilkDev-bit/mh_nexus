import { z } from 'zod';

// La CSP de producción prohíbe eval. Sin esto Zod prueba `new Function` al
// crear los esquemas y el navegador registra una violación de CSP en cada
// carga. Este módulo se importa PRIMERO en main.tsx (antes que los esquemas).
z.config({ jitless: true });
