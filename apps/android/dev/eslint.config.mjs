// "X is not defined" (a ReferenceError at start-up) must never reach a phone: lint the Android screens for it.
//   npm i --no-save eslint@9 globals && npx eslint -c apps/android/dev/eslint.config.mjs apps/android/ui/*.js
import globals from 'globals';
export default [{
  files: ['**/*.js'],
  languageOptions: { ecmaVersion: 2023, sourceType: 'script', globals: { ...globals.browser, I18N: 'readonly' } },
  rules: { 'no-undef': 'error' },
}];
