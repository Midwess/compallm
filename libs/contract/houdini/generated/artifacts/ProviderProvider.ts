import type { ProviderModelCapability$options, ThinkingEffortLevel$options, UpstreamProtocol$options } from "$houdini/graphql/enums";
const artifact = {
    "name": "ProviderProvider",
    "kind": "HoudiniQuery",
    "hash": "80ea54f81e816d368ec3d396242ac442b0704c5bcb1a71a461e91f592f54cc49",
    "raw": `query ProviderProvider($providerId: ID!) {
    integratedProvider(id: $providerId) {
        node {
            id
            name
            providerCatalogId
            catalog {
                name
                headerNames
                logoUrl
                baseUrl
                __typename
            }
            models {
                enabled
                id
                catalog {
                    catalogKey
                    headerNames
                    bodyDefaults {
                        key
                        value
                        __typename
                    }
                    name
                    capabilities
                    inputPrice
                    outputPrice
                    cachedPrice
                    protocol
                    path
                    contextTokens
                    text {
                        input {
                            configuration {
                                maxTokens
                                __typename
                            }
                            __typename
                        }
                        output {
                            configuration {
                                maxTokens
                                thinking {
                                    configuration {
                                        effortMapping {
                                            level
                                            value
                                            __typename
                                        }
                                        __typename
                                    }
                                    __typename
                                }
                                __typename
                            }
                            __typename
                        }
                        __typename
                    }
                    __typename
                }
                __typename
            }
            __typename
        }
        __typename
    }
}
`,

    "rootType": "Query",
    "stripVariables": [] as Array<string>,

    "selection": {
        "fields": {
            "integratedProvider": {
                "type": "IntegratedProviderPayload",
                "keyRaw": "integratedProvider(id: $providerId)",
                "nullable": true,

                "selection": {
                    "fields": {
                        "node": {
                            "type": "IntegratedProvider",
                            "keyRaw": "node",

                            "selection": {
                                "fields": {
                                    "id": {
                                        "type": "ID",
                                        "keyRaw": "id",
                                        "visible": true,
                                    },

                                    "name": {
                                        "type": "String",
                                        "keyRaw": "name",
                                        "visible": true,
                                    },

                                    "providerCatalogId": {
                                        "type": "ID",
                                        "keyRaw": "providerCatalogId",
                                        "nullable": true,
                                        "visible": true,
                                    },

                                    "catalog": {
                                        "type": "IntegratedProviderCatalog",
                                        "keyRaw": "catalog",

                                        "selection": {
                                            "fields": {
                                                "name": {
                                                    "type": "String",
                                                    "keyRaw": "name",
                                                    "visible": true,
                                                },

                                                "headerNames": {
                                                    "type": "String",
                                                    "keyRaw": "headerNames",
                                                    "visible": true,
                                                },

                                                "logoUrl": {
                                                    "type": "String",
                                                    "keyRaw": "logoUrl",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "baseUrl": {
                                                    "type": "String",
                                                    "keyRaw": "baseUrl",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "__typename": {
                                                    "type": "String",
                                                    "keyRaw": "__typename",
                                                },
                                            },
                                        },

                                        "visible": true,
                                    },

                                    "models": {
                                        "type": "IntegratedModel",
                                        "keyRaw": "models",

                                        "selection": {
                                            "fields": {
                                                "enabled": {
                                                    "type": "Boolean",
                                                    "keyRaw": "enabled",
                                                    "visible": true,
                                                },

                                                "id": {
                                                    "type": "ID",
                                                    "keyRaw": "id",
                                                    "visible": true,
                                                },

                                                "catalog": {
                                                    "type": "IntegratedModelCatalog",
                                                    "keyRaw": "catalog",

                                                    "selection": {
                                                        "fields": {
                                                            "catalogKey": {
                                                                "type": "String",
                                                                "keyRaw": "catalogKey",
                                                                "visible": true,
                                                            },

                                                            "headerNames": {
                                                                "type": "String",
                                                                "keyRaw": "headerNames",
                                                                "visible": true,
                                                            },

                                                            "bodyDefaults": {
                                                                "type": "ConfigurationEntry",
                                                                "keyRaw": "bodyDefaults",

                                                                "selection": {
                                                                    "fields": {
                                                                        "key": {
                                                                            "type": "String",
                                                                            "keyRaw": "key",
                                                                            "visible": true,
                                                                        },

                                                                        "value": {
                                                                            "type": "String",
                                                                            "keyRaw": "value",
                                                                            "visible": true,
                                                                        },

                                                                        "__typename": {
                                                                            "type": "String",
                                                                            "keyRaw": "__typename",
                                                                        },
                                                                    },
                                                                },

                                                                "visible": true,
                                                            },

                                                            "name": {
                                                                "type": "String",
                                                                "keyRaw": "name",
                                                                "visible": true,
                                                            },

                                                            "capabilities": {
                                                                "type": "ProviderModelCapability",
                                                                "keyRaw": "capabilities",
                                                                "visible": true,
                                                            },

                                                            "inputPrice": {
                                                                "type": "String",
                                                                "keyRaw": "inputPrice",
                                                                "nullable": true,
                                                                "visible": true,
                                                            },

                                                            "outputPrice": {
                                                                "type": "String",
                                                                "keyRaw": "outputPrice",
                                                                "nullable": true,
                                                                "visible": true,
                                                            },

                                                            "cachedPrice": {
                                                                "type": "String",
                                                                "keyRaw": "cachedPrice",
                                                                "nullable": true,
                                                                "visible": true,
                                                            },

                                                            "protocol": {
                                                                "type": "UpstreamProtocol",
                                                                "keyRaw": "protocol",
                                                                "nullable": true,
                                                                "visible": true,
                                                            },

                                                            "path": {
                                                                "type": "String",
                                                                "keyRaw": "path",
                                                                "nullable": true,
                                                                "visible": true,
                                                            },

                                                            "contextTokens": {
                                                                "type": "ContextTokens",
                                                                "keyRaw": "contextTokens",
                                                                "nullable": true,
                                                                "visible": true,
                                                            },

                                                            "text": {
                                                                "type": "TextCapabilities",
                                                                "keyRaw": "text",

                                                                "selection": {
                                                                    "fields": {
                                                                        "input": {
                                                                            "type": "TextInputSupport",
                                                                            "keyRaw": "input",

                                                                            "selection": {
                                                                                "fields": {
                                                                                    "configuration": {
                                                                                        "type": "TextInputConfiguration",
                                                                                        "keyRaw": "configuration",
                                                                                        "nullable": true,

                                                                                        "selection": {
                                                                                            "fields": {
                                                                                                "maxTokens": {
                                                                                                    "type": "Float",
                                                                                                    "keyRaw": "maxTokens",
                                                                                                    "nullable": true,
                                                                                                    "visible": true,
                                                                                                },

                                                                                                "__typename": {
                                                                                                    "type": "String",
                                                                                                    "keyRaw": "__typename",
                                                                                                },
                                                                                            },
                                                                                        },

                                                                                        "visible": true,
                                                                                    },

                                                                                    "__typename": {
                                                                                        "type": "String",
                                                                                        "keyRaw": "__typename",
                                                                                    },
                                                                                },
                                                                            },

                                                                            "visible": true,
                                                                        },

                                                                        "output": {
                                                                            "type": "TextGenerationSupport",
                                                                            "keyRaw": "output",

                                                                            "selection": {
                                                                                "fields": {
                                                                                    "configuration": {
                                                                                        "type": "TextGenerationConfiguration",
                                                                                        "keyRaw": "configuration",
                                                                                        "nullable": true,

                                                                                        "selection": {
                                                                                            "fields": {
                                                                                                "maxTokens": {
                                                                                                    "type": "Float",
                                                                                                    "keyRaw": "maxTokens",
                                                                                                    "nullable": true,
                                                                                                    "visible": true,
                                                                                                },

                                                                                                "thinking": {
                                                                                                    "type": "ThinkingSupport",
                                                                                                    "keyRaw": "thinking",

                                                                                                    "selection": {
                                                                                                        "fields": {
                                                                                                            "configuration": {
                                                                                                                "type": "ThinkingConfiguration",
                                                                                                                "keyRaw": "configuration",
                                                                                                                "nullable": true,

                                                                                                                "selection": {
                                                                                                                    "fields": {
                                                                                                                        "effortMapping": {
                                                                                                                            "type": "ThinkingEffort",
                                                                                                                            "keyRaw": "effortMapping",

                                                                                                                            "selection": {
                                                                                                                                "fields": {
                                                                                                                                    "level": {
                                                                                                                                        "type": "ThinkingEffortLevel",
                                                                                                                                        "keyRaw": "level",
                                                                                                                                        "visible": true,
                                                                                                                                    },

                                                                                                                                    "value": {
                                                                                                                                        "type": "String",
                                                                                                                                        "keyRaw": "value",
                                                                                                                                        "visible": true,
                                                                                                                                    },

                                                                                                                                    "__typename": {
                                                                                                                                        "type": "String",
                                                                                                                                        "keyRaw": "__typename",
                                                                                                                                    },
                                                                                                                                },
                                                                                                                            },

                                                                                                                            "visible": true,
                                                                                                                        },

                                                                                                                        "__typename": {
                                                                                                                            "type": "String",
                                                                                                                            "keyRaw": "__typename",
                                                                                                                        },
                                                                                                                    },
                                                                                                                },

                                                                                                                "visible": true,
                                                                                                            },

                                                                                                            "__typename": {
                                                                                                                "type": "String",
                                                                                                                "keyRaw": "__typename",
                                                                                                            },
                                                                                                        },
                                                                                                    },

                                                                                                    "visible": true,
                                                                                                },

                                                                                                "__typename": {
                                                                                                    "type": "String",
                                                                                                    "keyRaw": "__typename",
                                                                                                },
                                                                                            },
                                                                                        },

                                                                                        "visible": true,
                                                                                    },

                                                                                    "__typename": {
                                                                                        "type": "String",
                                                                                        "keyRaw": "__typename",
                                                                                    },
                                                                                },
                                                                            },

                                                                            "visible": true,
                                                                        },

                                                                        "__typename": {
                                                                            "type": "String",
                                                                            "keyRaw": "__typename",
                                                                        },
                                                                    },
                                                                },

                                                                "visible": true,
                                                            },

                                                            "__typename": {
                                                                "type": "String",
                                                                "keyRaw": "__typename",
                                                            },
                                                        },
                                                    },

                                                    "visible": true,
                                                },

                                                "__typename": {
                                                    "type": "String",
                                                    "keyRaw": "__typename",
                                                },
                                            },
                                        },

                                        "visible": true,
                                    },

                                    "__typename": {
                                        "type": "String",
                                        "keyRaw": "__typename",
                                    },
                                },
                            },

                            "visible": true,
                        },

                        "__typename": {
                            "type": "String",
                            "keyRaw": "__typename",
                        },
                    },
                },

                "visible": true,
            },
        },
    },

    "pluginData": {},

    "input": {
        "fields": {
            "providerId": "ID",
        },

        "types": {},

        "defaults": {},

        "runtimeScalars": {},
    },

    "policy": "CacheOrNetwork",
    "partial": false
} as const

export default artifact

export type ProviderProvider = {
	readonly "input": ProviderProvider$input;
	readonly "result": ProviderProvider$result | undefined;
};

export type ProviderProvider$result = {
	readonly integratedProvider: {
		readonly node: {
			readonly id: string;
			readonly name: string;
			readonly providerCatalogId: string | null;
			readonly catalog: {
				readonly name: string;
				readonly headerNames: (string)[];
				readonly logoUrl: string | null;
				readonly baseUrl: string | null;
			};
			readonly models: ({
				readonly enabled: boolean;
				readonly id: string;
				readonly catalog: {
					readonly catalogKey: string;
					readonly headerNames: (string)[];
					readonly bodyDefaults: ({
						readonly key: string;
						readonly value: string;
					})[];
					readonly name: string;
					readonly capabilities: (ProviderModelCapability$options)[];
					readonly inputPrice: string | null;
					readonly outputPrice: string | null;
					readonly cachedPrice: string | null;
					readonly protocol: UpstreamProtocol$options | null;
					readonly path: string | null;
					readonly contextTokens: number | null;
					readonly text: {
						readonly input: {
							readonly configuration: {
								readonly maxTokens: number | null;
							} | null;
						};
						readonly output: {
							readonly configuration: {
								readonly maxTokens: number | null;
								readonly thinking: {
									readonly configuration: {
										readonly effortMapping: ({
											readonly level: ThinkingEffortLevel$options;
											readonly value: string;
										})[];
									} | null;
								};
							} | null;
						};
					};
				};
			})[];
		};
	} | null;
};

export type ProviderProvider$input = {
	providerId: string;
};

export type ProviderProvider$unmasked = {
	readonly integratedProvider: {
		readonly node: {
			readonly id: string;
			readonly name: string;
			readonly providerCatalogId: string | null;
			readonly catalog: {
				readonly name: string;
				readonly headerNames: (string)[];
				readonly logoUrl: string | null;
				readonly baseUrl: string | null;
				readonly __typename: "IntegratedProviderCatalog";
			};
			readonly models: ({
				readonly enabled: boolean;
				readonly id: string;
				readonly catalog: {
					readonly catalogKey: string;
					readonly headerNames: (string)[];
					readonly bodyDefaults: ({
						readonly key: string;
						readonly value: string;
						readonly __typename: "ConfigurationEntry";
					})[];
					readonly name: string;
					readonly capabilities: (ProviderModelCapability$options)[];
					readonly inputPrice: string | null;
					readonly outputPrice: string | null;
					readonly cachedPrice: string | null;
					readonly protocol: UpstreamProtocol$options | null;
					readonly path: string | null;
					readonly contextTokens: number | null;
					readonly text: {
						readonly input: {
							readonly configuration: {
								readonly maxTokens: number | null;
								readonly __typename: "TextInputConfiguration";
							} | null;
							readonly __typename: "TextInputSupport";
						};
						readonly output: {
							readonly configuration: {
								readonly maxTokens: number | null;
								readonly thinking: {
									readonly configuration: {
										readonly effortMapping: ({
											readonly level: ThinkingEffortLevel$options;
											readonly value: string;
											readonly __typename: "ThinkingEffort";
										})[];
										readonly __typename: "ThinkingConfiguration";
									} | null;
									readonly __typename: "ThinkingSupport";
								};
								readonly __typename: "TextGenerationConfiguration";
							} | null;
							readonly __typename: "TextGenerationSupport";
						};
						readonly __typename: "TextCapabilities";
					};
					readonly __typename: "IntegratedModelCatalog";
				};
				readonly __typename: "IntegratedModel";
			})[];
			readonly __typename: "IntegratedProvider";
		};
		readonly __typename: "IntegratedProviderPayload";
	} | null;
};

export type ProviderProvider$artifact = typeof artifact

"HoudiniHash=80ea54f81e816d368ec3d396242ac442b0704c5bcb1a71a461e91f592f54cc49"
