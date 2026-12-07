import { useController } from './controller'
import { ProviderFieldsInput } from '@compallm/contract/provider'
import { ProviderPatchInput } from '@compallm/contract/validation'
import { contractResult } from '../../../components/form'
import { parseProvider } from './validation'
import { modelDraftRules } from './configuration'
export function useProviderForm() {
  const controller = useController()
  const form = controller.store.form
  $effect(() => {
    const installed = controller.store.getState().intent === 'edit' && !!controller.onReplaceKey
    form.configure({
      mode: installed ? 'blur' : 'button',
      command: !installed,
      fields: {
        name: { accepts: (value) => ProviderFieldsInput.name(String(value)), group: 'integration' },
        baseUrl: { accepts: (value) => ProviderFieldsInput.baseUrl(String(value)) },
        apiKey: { accepts: (value) => ProviderFieldsInput.apiKey(String(value)), mode: 'button' },
        ...modelDraftRules,
      },
      changed: (field, value) => {
        if (field === 'name' || field === 'baseUrl' || field === 'apiKey') controller.onConnectionChanged(field, String(value))
        if (field === 'models' || field.startsWith('models[')) controller.onModelsChanged(controller.store.getState().models)
        if (field === 'headers' || field.startsWith('headers.'))
          controller.onHeadersChanged?.(controller.store.getState().headers)
        if (field === 'modelDraft.path') controller.onModelDraftChanged({ path: '/' + String(value).replace(/^\/+/, '') })
        else if (field.startsWith('modelDraft.'))
          controller.onModelDraftChanged({
            ...(controller.store.form.get('modelDraft') as import('./types').ModelDraft),
            ...(field === 'modelDraft.effortMapping'
              ? { thinkingLevels: Object.keys(value as object) as import('./types').ThinkingLevel[] }
              : {}),
          })
      },
      parse: (values, names) => {
        if (installed) {
          const patch = {
            ...(names.includes('name') ? { name: values.name } : {}),
            ...(names.includes('baseUrl') ? { baseUrl: values.baseUrl } : {}),
            ...(names.some((name) => name === 'headers' || name.startsWith('headers.') || name.startsWith('headers['))
              ? {
                  headers: values.headers
                    ?.filter(({ key }) => key)
                    .map(({ key, value }) => ({ key, value: value || undefined })),
                }
              : {}),
          }
          const result = ProviderPatchInput.safeParse(patch)
          return Object.keys(patch).length ? contractResult(result, values) : { values }
        }
        if (controller.store.getState().templatePreview && !controller.store.getState().creationEnabled) return { values }
        if (controller.store.getState().creationEnabled) return parseProvider({ ...controller.store.getState(), ...values })
        const name = names[0]
        if (names.length === 1 && (name === 'baseUrl' || name === 'apiKey')) {
          const patch =
            name === 'apiKey' && !values.apiKey && controller.store.getState().intent === 'edit' ? {} : { [name]: values[name] }
          if (!Object.keys(patch).length) return { values }
          const result = ProviderPatchInput.safeParse(patch)
          return contractResult(result, result.success ? { ...values, [name]: result.data[name] } : values)
        }
        const state = { ...controller.store.getState(), ...values }
        const result = parseProvider(state)
        return result.issues ? result : { values: { ...values, ...result.values } }
      },
      submit: async (values, _patch, _signal, names) => {
        if (installed) {
          const patch = {
            ...(names.includes('name') ? { name: values.name } : {}),
            ...(names.includes('baseUrl') ? { baseUrl: values.baseUrl } : {}),
            ...(names.some((name) => name === 'headers' || name.startsWith('headers.') || name.startsWith('headers['))
              ? { headers: values.headers?.filter(({ key }) => key) }
              : {}),
          }
          return Object.keys(patch).length ? ((await controller.onSaveProvider(values, patch)) ?? false) : {}
        }
        const result =
          controller.store.getState().intent === 'edit'
            ? await controller.onSaveProvider(values)
            : await controller.onCreateProvider(values)
        return result && typeof result === 'object' ? result : false
      },
    })
  })
}
